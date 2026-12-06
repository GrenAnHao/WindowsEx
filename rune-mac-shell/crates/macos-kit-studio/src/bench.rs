//! 1:1 Figma Official Ground-Truth vs Rune Live Render Alignment Bench (`Phase A`).
//!
//! Loads the verbatim 4x `figma-native` WebGPU composite PNGs from `docs/macos27-audit/renders/`,
//! crops each board to its exact Figma `Light Examples` / `Dark Examples` card rectangle, renders
//! coordinate-matched live Rune controls at identical logical dimensions and backgrounds, and
//! provides all 3 visual verification modes:
//! - [`CompareMode::SideBySide`]: Official Figma PNG alongside live Rune rendering at 1:1 scale.
//! - [`CompareMode::OnionSkin`]: Semi-transparent Figma PNG (`50%` default, scrubbable `0%..100%`)
//!   overlaid directly on top of live Rune controls for instant sub-pixel geometric inspection.
//! - [`CompareMode::PixelDiff`]: Offscreen GPU-rendered Rune buffer vs Figma PNG computing
//!   `|Figma_RGB - Rune_RGB| * 5.0` thermal error heatmap + quantitative MAE / match-rate metrics.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use macos_kit::controls::{
    BadgeStyle, MacBadge, MacButton, MacDial, MacSegmentedControl, MacSlider, MacSwitch,
    SegmentedStyle, SliderMode,
};
use macos_kit::materials::{apply_elevation_shadow, apply_liquid_glass};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::{FloatingElevation, GlassTier};
use macos_kit::tokens::typography::{
    MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS, MacTextRole, MacTextStyleExt, MacTypography,
};
use macos_kit::{
    ControlSize, ControlState, GlassBackdropMode, MacAccent, MacLanguage, MacTheme, SurfaceContext,
};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Color, Cx, El, Env, Pixels, Runtime, Tx, col, el, row, text};

use crate::state::{CompareMode, StudioState};

fn set_mipmapped_rgba(pixels: &Pixels, width: u32, height: u32, rgba: Vec<u8>) {
    const MAX_MIP_SIDE: u32 = 8192;
    if width == 0 || height == 0 || width > MAX_MIP_SIDE || height > MAX_MIP_SIDE {
        pixels.set(width, height, rgba);
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let cache = rune::ImageCache::new(Arc::new(move || {
        let _ = tx.send(());
    }));
    cache.rgba_into(pixels, width, height, rgba);
    let _ = rx.recv_timeout(std::time::Duration::from_millis(500));
}

/// Phase A 1:1 Alignment Bench specimen families.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum BenchKind {
    #[default]
    Switches,
    Sliders,
    Segmented,
}

impl BenchKind {
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Switches => 0,
            Self::Sliders => 1,
            Self::Segmented => 2,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Switches,
            1 => Self::Sliders,
            _ => Self::Segmented,
        }
    }

    #[inline]
    pub const fn title(self, lang: MacLanguage) -> &'static str {
        match (self, lang) {
            (Self::Switches, MacLanguage::En) => "Toggles (Switch)",
            (Self::Switches, MacLanguage::Zh) => "开关 (Switch)",
            (Self::Sliders, MacLanguage::En) => "Sliders & Dials",
            (Self::Sliders, MacLanguage::Zh) => "滑块与旋钮 (Sliders)",
            (Self::Segmented, MacLanguage::En) => "Segmented Controls",
            (Self::Segmented, MacLanguage::Zh) => "分段控件 (Segmented)",
        }
    }

    #[inline]
    pub const fn figma_node_tag(self, dark: bool) -> &'static str {
        match (self, dark) {
            (Self::Switches, false) => "Figma 478:932 · Light Examples (380×380)",
            (Self::Switches, true) => "Figma 4347:10671 · Dark Examples (380×380)",
            (Self::Sliders, false) => "Figma 293:1110 · Light Examples (1140×650)",
            (Self::Sliders, true) => "Figma 4348:4625 · Dark Examples (1140×650)",
            (Self::Segmented, false) => "Figma 4346:8879 · Light Examples (340×220)",
            (Self::Segmented, true) => "Figma 4346:8895 · Dark Examples (340×220)",
        }
    }

    /// Exact logical `(width_pt, height_pt)` of the Figma Examples section.
    #[inline]
    pub const fn logical_size(self) -> (f32, f32) {
        match self {
            Self::Switches => (380.0, 380.0),
            Self::Sliders => (1140.0, 650.0),
            Self::Segmented => (340.0, 220.0),
        }
    }

    /// Relative path under `docs/macos27-audit/renders/` and exact 4x pixel crop `(x, y, w, h)`.
    #[inline]
    pub const fn png_spec(self, dark: bool) -> (&'static str, (u32, u32, u32, u32)) {
        match (self, dark) {
            (Self::Switches, false) => ("track-2/toggles_switches_light.png", (218, 206, 1520, 1520)),
            (Self::Switches, true) => ("track-2/toggles_switches_dark.png", (218, 206, 1520, 1520)),
            (Self::Sliders, false) => ("track-2/sliders_light_examples.png", (160, 160, 4560, 2600)),
            (Self::Sliders, true) => ("track-2/sliders_dark_examples.png", (160, 160, 4560, 2600)),
            (Self::Segmented, false) => ("track-3/segmented_light.png", (160, 160, 1360, 880)),
            (Self::Segmented, true) => ("track-3/segmented_dark.png", (160, 160, 1360, 880)),
        }
    }

    /// Exact background color sampled from the official Figma Examples section PNG.
    #[inline]
    pub fn board_bg(self, dark: bool) -> Color {
        match (self, dark) {
            (Self::Switches, true) => srgb_rgba(31, 31, 31, 1.0),
            (Self::Sliders | Self::Segmented, true) => srgb_rgba(30, 30, 30, 1.0),
            (_, false) => Color::WHITE,
        }
    }
}

/// Decoded, cropped, and 2x box-downsampled official Figma reference asset.
#[derive(Clone)]
pub struct RefAsset {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub pixels: Pixels,
}

/// Quantitative error summary computed from `|Figma_RGB - Rune_RGB|`.
#[derive(Clone, Copy, Debug)]
pub struct DiffStats {
    pub mae_lsb: f32,
    pub rmse_lsb: f32,
    pub over_2_lsb_pct: f32,
    pub within_8_pct: f32,
    pub hot_over_24_pct: f32,
    pub max_diff: u8,
}

/// Cached offscreen GPU diff heatmap and quantitative stats.
#[derive(Clone)]
pub struct DiffAsset {
    pub pixels: Pixels,
    pub stats: DiffStats,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RefCacheKey {
    kind: BenchKind,
    dark: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DiffCacheKey {
    kind: BenchKind,
    dark: bool,
    high_contrast: bool,
    reduce_transparency: bool,
    accent: MacAccent,
    segmented_style: SegmentedStyle,
}

static REF_CACHE: Mutex<Vec<(RefCacheKey, RefAsset)>> = Mutex::new(Vec::new());
static DIFF_CACHE: Mutex<Vec<(DiffCacheKey, DiffAsset)>> = Mutex::new(Vec::new());

fn resolve_audit_renders_dir() -> Option<PathBuf> {
    let candidates = [
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/macos27-audit/renders"),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/macos27-audit/renders"),
        PathBuf::from("docs/macos27-audit/renders"),
        PathBuf::from("../docs/macos27-audit/renders"),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}

/// Loads, crops to the exact Figma section rectangle, and 2×2 box-downsamples (`4x -> 2x`)
/// an official `figma-native` Ground Truth PNG.
pub fn load_figma_reference(kind: BenchKind, dark: bool) -> Result<RefAsset, String> {
    let key = RefCacheKey { kind, dark };
    if let Ok(guard) = REF_CACHE.lock()
        && let Some((_, existing)) = guard.iter().find(|(k, _)| *k == key)
    {
        return Ok(existing.clone());
    }

    let renders_dir = resolve_audit_renders_dir()
        .ok_or_else(|| "docs/macos27-audit/renders directory not found".to_owned())?;
    let (rel_path, (cx, cy, cw, ch)) = kind.png_spec(dark);
    let full_path = renders_dir.join(rel_path);
    let file = File::open(&full_path)
        .map_err(|e| format!("failed to open '{}': {e}", full_path.display()))?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("failed to decode PNG header '{}': {e}", full_path.display()))?;
    let mut raw = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader
        .next_frame(&mut raw)
        .map_err(|e| format!("failed to decode PNG frame '{}': {e}", full_path.display()))?;
    let src_w = info.width;
    let src_h = info.height;
    let bpp = match info.color_type {
        png::ColorType::Rgba => 4usize,
        png::ColorType::Rgb => 3usize,
        other => return Err(format!("unsupported PNG color type {other:?}")),
    };

    // Exact 2x2 box-filter crop from 4x source -> crisp 2x Retina target (`cw/2 × ch/2`).
    let out_w = (cw / 2).max(1);
    let out_h = (ch / 2).max(1);
    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    let sample_rgba = |x: u32, y: u32| -> [u32; 4] {
        let sx = x.min(src_w.saturating_sub(1)) as usize;
        let sy = y.min(src_h.saturating_sub(1)) as usize;
        let idx = (sy * (src_w as usize) + sx) * bpp;
        if bpp == 4 {
            [
                u32::from(raw[idx]),
                u32::from(raw[idx + 1]),
                u32::from(raw[idx + 2]),
                u32::from(raw[idx + 3]),
            ]
        } else {
            [
                u32::from(raw[idx]),
                u32::from(raw[idx + 1]),
                u32::from(raw[idx + 2]),
                255,
            ]
        }
    };

    for oy in 0..out_h {
        let sy0 = cy + oy * 2;
        let sy1 = sy0 + 1;
        for ox in 0..out_w {
            let sx0 = cx + ox * 2;
            let sx1 = sx0 + 1;
            let p00 = sample_rgba(sx0, sy0);
            let p10 = sample_rgba(sx1, sy0);
            let p01 = sample_rgba(sx0, sy1);
            let p11 = sample_rgba(sx1, sy1);
            let dst = ((oy as usize) * (out_w as usize) + (ox as usize)) * 4;
            for ch_i in 0..4 {
                out[dst + ch_i] = ((p00[ch_i] + p10[ch_i] + p01[ch_i] + p11[ch_i] + 2) / 4) as u8;
            }
        }
    }

    drop(raw);
    let pixels = Pixels::new();
    set_mipmapped_rgba(&pixels, out_w, out_h, out.clone());
    let asset = RefAsset {
        width: out_w,
        height: out_h,
        rgba: Arc::new(out),
        pixels,
    };

    if let Ok(mut guard) = REF_CACHE.lock() {
        while guard.len() >= 2 {
            guard.remove(0);
        }
        guard.push((key, asset.clone()));
    }
    Ok(asset)
}

/// Exact 30-instance coordinate table extracted from `docs/macos27-audit/trees/switches_exact_coords.json`
/// (`Light Examples 478:932` & `Dark Examples 4347:10671`, board origin `(0, 0)`, `380×380`).
#[derive(Clone, Copy)]
struct FigmaSwitchInstanceSpec {
    rel_x: f32,
    rel_y: f32,
    size: ControlSize,
    on: bool,
    state: ControlState,
    disabled: bool,
    slug: &'static str,
}

const FIGMA_SWITCH_SPECS: [FigmaSwitchInstanceSpec; 30] = [
    // Row 1: Off Idle (y = 20.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 20.0, size: ControlSize::Mini, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 20.0, size: ControlSize::Small, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 20.0, size: ControlSize::Medium, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 20.0, size: ControlSize::Large, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 20.0, size: ControlSize::ExtraLarge, on: false, state: ControlState::Rest, disabled: false, slug: "off-idle-4" },
    // Row 2: Off Clicked (y = 80.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 80.0, size: ControlSize::Mini, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 80.0, size: ControlSize::Small, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 80.0, size: ControlSize::Medium, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 80.0, size: ControlSize::Large, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 80.0, size: ControlSize::ExtraLarge, on: false, state: ControlState::Pressed, disabled: false, slug: "off-clicked-4" },
    // Row 3: Off Disabled (y = 140.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 140.0, size: ControlSize::Mini, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 140.0, size: ControlSize::Small, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 140.0, size: ControlSize::Medium, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 140.0, size: ControlSize::Large, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 140.0, size: ControlSize::ExtraLarge, on: false, state: ControlState::Disabled, disabled: true, slug: "off-dis-4" },
    // Row 4: On Idle (y = 200.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 200.0, size: ControlSize::Mini, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 200.0, size: ControlSize::Small, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 200.0, size: ControlSize::Medium, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 200.0, size: ControlSize::Large, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 200.0, size: ControlSize::ExtraLarge, on: true, state: ControlState::Rest, disabled: false, slug: "on-idle-4" },
    // Row 5: On Clicked (y = 260.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 260.0, size: ControlSize::Mini, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 260.0, size: ControlSize::Small, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 260.0, size: ControlSize::Medium, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 260.0, size: ControlSize::Large, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 260.0, size: ControlSize::ExtraLarge, on: true, state: ControlState::Pressed, disabled: false, slug: "on-clicked-4" },
    // Row 6: On Disabled (y = 320.0)
    FigmaSwitchInstanceSpec { rel_x: 20.0, rel_y: 320.0, size: ControlSize::Mini, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-0" },
    FigmaSwitchInstanceSpec { rel_x: 70.0, rel_y: 320.0, size: ControlSize::Small, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-1" },
    FigmaSwitchInstanceSpec { rel_x: 130.0, rel_y: 320.0, size: ControlSize::Medium, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-2" },
    FigmaSwitchInstanceSpec { rel_x: 200.0, rel_y: 320.0, size: ControlSize::Large, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-3" },
    FigmaSwitchInstanceSpec { rel_x: 280.0, rel_y: 320.0, size: ControlSize::ExtraLarge, on: true, state: ControlState::Disabled, disabled: true, slug: "on-dis-4" },
];

/// Builds the 1:1 coordinate-matched Rune specimen for Figma `478:932` / `4347:10671` (`380×380`).
pub fn build_switches_specimen(theme: &MacTheme) -> El {
    let base_theme = theme
        .with_context(SurfaceContext::ContentArea)
        .with_backdrop_mode(GlassBackdropMode::InWindowBlur);
    let bg = BenchKind::Switches.board_bg(base_theme.dark);
    let mut canvas = el()
        .key("bench-switches-rune")
        .size(380.0, 380.0)
        .fill(bg);

    for item in FIGMA_SWITCH_SPECS {
        let sw = MacSwitch::new(item.on)
            .key(format!("bench-sw-{}", item.slug))
            .label(format!("Switch {}", item.slug))
            .hide_label()
            .size(item.size)
            .state(item.state)
            .disabled(item.disabled)
            .build(&base_theme)
            .absolute(item.rel_x, item.rel_y);
        canvas = canvas.child(sw);
    }
    canvas
}

/// Builds the 1:1 coordinate-matched Rune specimen for Figma `293:1110` / `4348:4625` (`1140×650`).
pub fn build_sliders_specimen(theme: &MacTheme) -> El {
    let base_theme = theme
        .with_context(SurfaceContext::ContentArea)
        .with_backdrop_mode(GlassBackdropMode::InWindowBlur);
    let bg = BenchKind::Sliders.board_bg(base_theme.dark);
    let mut canvas = el()
        .key("bench-sliders-rune")
        .size(1140.0, 650.0)
        .fill(bg);

    let active_rows: [(ControlSize, f32); 5] = [
        (ControlSize::Mini, 30.0),
        (ControlSize::Small, 70.0),
        (ControlSize::Medium, 110.0),
        (ControlSize::Large, 150.0),
        (ControlSize::ExtraLarge, 190.0),
    ];
    let inactive_rows: [(ControlSize, f32); 5] = [
        (ControlSize::Mini, 251.0),
        (ControlSize::Small, 291.0),
        (ControlSize::Medium, 331.0),
        (ControlSize::Large, 371.0),
        (ControlSize::ExtraLarge, 411.0),
    ];
    let cols: [(f32, bool, Option<usize>, ControlState, &str); 8] = [
        (30.0, false, None, ControlState::Rest, "cont-idle"),
        (150.0, false, None, ControlState::Pressed, "cont-click"),
        (310.0, true, None, ControlState::Rest, "cb-idle"),
        (430.0, true, None, ControlState::Pressed, "cb-click"),
        (600.0, false, Some(5), ControlState::Rest, "tick-idle"),
        (720.0, false, Some(5), ControlState::Pressed, "tick-click"),
        (880.0, true, Some(5), ControlState::Rest, "cbt-idle"),
        (1000.0, true, Some(5), ControlState::Pressed, "cbt-click"),
    ];

    for (win_active, row_set, group_slug) in [
        (true, &active_rows, "act"),
        (false, &inactive_rows, "inact"),
    ] {
        for &(sz, y) in row_set {
            for &(x, center_biased, ticks, st, col_slug) in &cols {
                let sl = MacSlider::new(
                    format!("bench-sl-{group_slug}-{col_slug}-{}", sz.index()),
                    0.75,
                )
                .label(format!("Slider {group_slug} {col_slug} {}", sz.short_label()))
                .hide_label()
                .size(sz)
                .width(100.0)
                .center_biased(center_biased)
                .ticks(ticks)
                .edge_to_edge_scale(true)
                .state(st)
                .dragging(st == ControlState::Pressed)
                .window_active(win_active)
                .build(&base_theme)
                .absolute(x, y);
                canvas = canvas.child(sl);
            }
        }
    }

    // Bottom-left 3 × 5 `Dial (Circular Slider)` matrix (`y = 500, 542, 584`, 12 o'clock = `180.0`).
    let dial_cols: [(ControlSize, f32); 5] = [
        (ControlSize::Mini, 30.0),
        (ControlSize::Small, 68.0),
        (ControlSize::Medium, 106.0),
        (ControlSize::Large, 144.0),
        (ControlSize::ExtraLarge, 190.0),
    ];
    let dial_rows: [(f32, ControlState, bool, &str); 3] = [
        (500.0, ControlState::Rest, false, "idle"),
        (542.0, ControlState::Pressed, false, "click"),
        (584.0, ControlState::Disabled, true, "dis"),
    ];
    for (y, st, dis, rslug) in dial_rows {
        for (sz, x) in dial_cols {
            let d = MacDial::new(format!("bench-dial-{rslug}-{}", sz.index()), 180.0)
                .label(format!("Dial {rslug} {}", sz.short_label()))
                .hide_label()
                .size(sz)
                .state(st)
                .disabled(dis)
                .build(&base_theme)
                .absolute(x, y);
            canvas = canvas.child(d);
        }
    }
    canvas
}

/// Builds the 1:1 coordinate-matched Rune specimen for Figma `4346:8879` / `4346:8895` (`340×220`).
pub fn build_segmented_specimen(theme: &MacTheme, style: SegmentedStyle) -> El {
    let base_theme = theme
        .with_context(SurfaceContext::ContentArea)
        .with_backdrop_mode(GlassBackdropMode::InWindowBlur);
    let bg = BenchKind::Segmented.board_bg(base_theme.dark);
    let mut canvas = el()
        .key("bench-segmented-rune")
        .size(340.0, 220.0)
        .fill(bg);

    let rows: [(ControlSize, f32, f32, f32); 5] = [
        (ControlSize::Mini, 20.0, 20.0, 190.0),
        (ControlSize::Small, 20.0, 50.0, 222.0),
        (ControlSize::Medium, 20.0, 80.0, 270.0),
        (ControlSize::Large, 20.0, 120.0, 288.0),
        (ControlSize::ExtraLarge, 20.0, 160.0, 308.0),
    ];
    let labels = ["Label", "Label", "Label", "Label", "Label"];
    for (sz, x, y, w) in rows {
        let seg = MacSegmentedControl::new(&labels, Some(2))
            .key(format!("bench-seg-{}", sz.index()))
            .size(sz)
            .style(style)
            .width(w)
            .build(&base_theme)
            .absolute(x, y);
        canvas = canvas.child(seg);
    }
    canvas
}

/// Builds the live Rune specimen for `kind`.
pub fn build_specimen(kind: BenchKind, theme: &MacTheme, seg_style: SegmentedStyle) -> El {
    match kind {
        BenchKind::Switches => build_switches_specimen(theme),
        BenchKind::Sliders => build_sliders_specimen(theme),
        BenchKind::Segmented => build_segmented_specimen(theme, seg_style),
    }
}

#[derive(Clone, Copy)]
struct OffscreenSpecimenState {
    kind: BenchKind,
    theme: MacTheme,
    seg_style: SegmentedStyle,
}

fn offscreen_specimen_view(s: &OffscreenSpecimenState, _: &mut Cx<OffscreenSpecimenState>) -> El {
    build_specimen(s.kind, &s.theme, s.seg_style)
}

/// Renders the live Rune specimen offscreen at exact 2x Retina pixel dimensions matching the
/// cropped Figma Ground Truth PNG, and computes `|Figma_RGB - Rune_RGB| * 5.0` heatmap + stats.
pub fn compute_pixel_diff(
    kind: BenchKind,
    theme: &MacTheme,
    seg_style: SegmentedStyle,
) -> Result<DiffAsset, String> {
    let key = DiffCacheKey {
        kind,
        dark: theme.dark,
        high_contrast: theme.high_contrast,
        reduce_transparency: theme.reduce_transparency,
        accent: theme.accent,
        segmented_style: seg_style,
    };
    if let Ok(guard) = DIFF_CACHE.lock()
        && let Some((_, existing)) = guard.iter().find(|(k, _)| *k == key)
    {
        return Ok(existing.clone());
    }

    let figma = load_figma_reference(kind, theme.dark)?;
    let (w_dip, h_dip) = kind.logical_size();
    let scale = 2.0_f32;
    let pw = (w_dip * scale).round() as u32;
    let ph = (h_dip * scale).round() as u32;
    if figma.width != pw || figma.height != ph {
        return Err(format!(
            "dimension mismatch: Figma {}x{} vs Rune {}x{}",
            figma.width, figma.height, pw, ph
        ));
    }

    let gpu = Gpu::test_headless()
        .ok_or_else(|| "Gpu::test_headless() unavailable for Pixel Diff".to_owned())?;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let init = OffscreenSpecimenState {
        kind,
        theme: theme.with_dpi_scale(scale),
        seg_style,
    };
    let mut rt = Runtime::new(
        init,
        offscreen_specimen_view,
        (w_dip, h_dip),
        Env::new(theme.dark, scale),
    );
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &target,
        &mut rt,
    );
    let rune_rgba = target.read(&gpu.device);

    let pixel_count = (pw as usize) * (ph as usize);
    let mut diff_rgba = vec![0u8; pixel_count * 4];
    let mut sum_err: u64 = 0;
    let mut sum_sq_err: u64 = 0;
    let mut over_2: u64 = 0;
    let mut within_8: u64 = 0;
    let mut hot_24: u64 = 0;
    let mut max_diff: u8 = 0;

    for i in 0..pixel_count {
        let base = i * 4;
        let dr = figma.rgba[base].abs_diff(rune_rgba[base]);
        let dg = figma.rgba[base + 1].abs_diff(rune_rgba[base + 1]);
        let db = figma.rgba[base + 2].abs_diff(rune_rgba[base + 2]);
        let peak = dr.max(dg).max(db);
        sum_err += u64::from(dr) + u64::from(dg) + u64::from(db);
        sum_sq_err += u64::from(dr) * u64::from(dr)
            + u64::from(dg) * u64::from(dg)
            + u64::from(db) * u64::from(db);
        if peak > 2 {
            over_2 += 1;
        }
        if peak <= 8 {
            within_8 += 1;
        }
        if peak > 24 {
            hot_24 += 1;
        }
        if peak > max_diff {
            max_diff = peak;
        }

        // Exact `|Figma - Rune| * 5.0` amplified error + thermal color ramp so >2px geometric
        // drift pops unmistakably in blazing amber/red against dark match areas.
        let amp_r = (u16::from(dr) * 5).min(255) as u8;
        let amp_g = (u16::from(dg) * 5).min(255) as u8;
        let amp_b = (u16::from(db) * 5).min(255) as u8;
        let amp_peak = (u16::from(peak) * 5).min(255) as u8;

        let (hr, hg, hb) = if peak <= 2 {
            (8, 11, 18)
        } else if peak <= 12 {
            // Cool cyan-blue subtle anti-aliasing delta blended with amplified RGB
            (amp_r / 2, (amp_peak / 2).max(amp_g), amp_peak.max(amp_b))
        } else if peak <= 32 {
            // Vivid amber-gold noticeable delta
            (amp_peak, (amp_peak as u16 * 3 / 4) as u8, amp_b / 3)
        } else {
            // Blazing red -> white-hot geometric / color mismatch!
            let hot = (u16::from(peak.saturating_sub(32)) * 3).min(255) as u8;
            (255, hot / 2, hot / 3)
        };
        diff_rgba[base] = hr;
        diff_rgba[base + 1] = hg;
        diff_rgba[base + 2] = hb;
        diff_rgba[base + 3] = 255;
    }

    let denom = (pixel_count.max(1) * 3) as f32;
    let stats = DiffStats {
        mae_lsb: sum_err as f32 / denom,
        rmse_lsb: (sum_sq_err as f32 / denom).sqrt(),
        over_2_lsb_pct: (over_2 as f32 / pixel_count.max(1) as f32) * 100.0,
        within_8_pct: (within_8 as f32 / pixel_count.max(1) as f32) * 100.0,
        hot_over_24_pct: (hot_24 as f32 / pixel_count.max(1) as f32) * 100.0,
        max_diff,
    };
    let pixels = Pixels::new();
    set_mipmapped_rgba(&pixels, pw, ph, diff_rgba);
    let asset = DiffAsset { pixels, stats };

    if let Ok(mut guard) = DIFF_CACHE.lock() {
        while guard.len() >= 4 {
            guard.remove(0);
        }
        guard.push((key, asset.clone()));
    }
    Ok(asset)
}

fn lookup_cached_pixel_diff(
    kind: BenchKind,
    theme: &MacTheme,
    seg_style: SegmentedStyle,
) -> Option<DiffAsset> {
    let key = DiffCacheKey {
        kind,
        dark: theme.dark,
        high_contrast: theme.high_contrast,
        reduce_transparency: theme.reduce_transparency,
        accent: theme.accent,
        segmented_style: seg_style,
    };
    let guard = DIFF_CACHE.lock().ok()?;
    guard.iter().find(|(k, _)| *k == key).map(|(_, a)| a.clone())
}

fn clear_asset_vec<K, V>(slot: &Mutex<Vec<(K, V)>>, pixels_of: impl Fn(&V) -> &Pixels) {
    if let Ok(mut guard) = slot.lock() {
        for (_, item) in guard.drain(..) {
            pixels_of(&item).set(0, 0, Vec::new());
        }
        guard.shrink_to_fit();
    }
}

/// Clears cached Figma reference PNGs and pixel-diff heatmaps when leaving Overview.
pub fn clear_bench_caches() {
    clear_asset_vec(&REF_CACHE, |a| &a.pixels);
    clear_asset_vec(&DIFF_CACHE, |a| &a.pixels);
}

fn framed_board(label: &str, size: (f32, f32), dark: bool, content: El) -> El {
    let border = if dark {
        Color::WHITE.alpha(0.14)
    } else {
        Color::BLACK.alpha(0.12)
    };
    let hdr_fg = if dark {
        Color::WHITE.alpha(0.76)
    } else {
        Color::BLACK.alpha(0.72)
    };
    col()
        .gap(6.0)
        .items_start()
        .child(
            text(label)
                .font(MacTypography::single_line(MacTextRole::Caption1, true))
                .color(hdr_fg),
        )
        .child(
            el().size(size.0, size.1)
                .radius(10.0)
                .clip_rounded(10.0)
                .border(1.0, border)
                .child(content),
        )
}

#[allow(clippy::too_many_lines)]
fn build_metrics_side_card(
    kind: BenchKind,
    theme: &MacTheme,
    seg_style: SegmentedStyle,
    card_h: f32,
    auto_compute: bool,
) -> El {
    let palette = theme.palette();
    let diff = if auto_compute {
        Some(compute_pixel_diff(kind, theme, seg_style))
    } else {
        lookup_cached_pixel_diff(kind, theme, seg_style).map(Ok)
    };
    let bg = if theme.dark {
        srgb_rgba(255, 255, 255, 0.04)
    } else {
        srgb_rgba(0, 0, 0, 0.03)
    };
    let border = if theme.dark {
        Color::WHITE.alpha(0.10)
    } else {
        Color::BLACK.alpha(0.08)
    };
    let divider = if theme.dark {
        Color::WHITE.alpha(0.08)
    } else {
        Color::BLACK.alpha(0.07)
    };

    let metric_row = |label: &str, value: String, value_color: Color| {
        row()
            .w_full()
            .justify_between()
            .center_y()
            .py(6.0)
            .border_sides([0.0, 0.0, theme.hairline_dip(), 0.0], divider)
            .child(
                text(label)
                    .font(MacTypography::single_line(MacTextRole::Caption1, false))
                    .color(palette.label_secondary),
            )
            .child(
                text(value)
                    .font(MacTypography::single_line(MacTextRole::Subheadline, true).tabular_nums())
                    .color(value_color),
            )
    };

    let body = match diff {
        Some(Ok(d)) => {
            let s = d.stats;
            let mae_ok = s.mae_lsb < 4.0;
            let status_color = if mae_ok {
                srgb_rgba(48, 209, 88, 1.0)
            } else if s.mae_lsb <= 8.0 {
                srgb_rgba(255, 159, 10, 1.0)
            } else {
                srgb_rgba(255, 69, 58, 1.0)
            };
            col()
                .w_full()
                .gap(2.0)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .pb(6.0)
                        .child(
                            text(theme.tr("Live Pixel Audit", "实时定量对账指标"))
                                .font(MacTypography::single_line(MacTextRole::Headline, false))
                                .color(palette.label_primary),
                        )
                        .child(
                            MacBadge::new(if mae_ok {
                                theme.tr("PASS < 4 LSB", "达标 < 4 LSB")
                            } else {
                                theme.tr("CHECK", "待校准")
                            })
                            .badge_style(if mae_ok {
                                BadgeStyle::Success
                            } else {
                                BadgeStyle::Warning
                            })
                            .build(theme),
                        ),
                )
                .child(metric_row(
                    "MAE",
                    format!("{:.2} / 255", s.mae_lsb),
                    status_color,
                ))
                .child(metric_row(
                    "RMSE",
                    format!("{:.2} LSB", s.rmse_lsb),
                    palette.label_primary,
                ))
                .child(metric_row(
                    theme.tr("> 2 LSB Diff", "> 2 LSB 差异占比"),
                    format!("{:.2}%", s.over_2_lsb_pct),
                    palette.label_primary,
                ))
                .child(metric_row(
                    theme.tr("<= 8 LSB Match", "<= 8 LSB 吻合率"),
                    format!("{:.1}%", s.within_8_pct),
                    palette.label_primary,
                ))
                .child(metric_row(
                    theme.tr("> 24 LSB Hot", "> 24 LSB 偏移占比"),
                    format!("{:.2}%", s.hot_over_24_pct),
                    palette.label_secondary,
                ))
                .child(metric_row(
                    theme.tr("Peak Δ", "峰值差"),
                    format!("{} LSB", s.max_diff),
                    palette.label_secondary,
                ))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .pt(6.0)
                        .child(
                            text(theme.tr("Board Surface", "基准画板"))
                                .font(MacTypography::single_line(MacTextRole::Caption1, false))
                                .color(palette.label_secondary),
                        )
                        .child(
                            text(if theme.dark { "#1E1E1E Dark" } else { "#FFFFFF Light" })
                                .font(MacTypography::single_line(MacTextRole::Caption1, true).tabular_nums())
                                .color(palette.label_secondary),
                        ),
                )
        }
        Some(Err(err)) => text(format!("Audit unavailable: {err}"))
            .font(MacTypography::style(MacTextRole::Caption1, false))
            .color(palette.label_secondary)
            .wrap(),
        None => col()
            .w_full()
            .gap(10.0)
            .child(
                text(theme.tr("Live Pixel Audit", "实时定量对账指标"))
                    .font(MacTypography::single_line(MacTextRole::Headline, false))
                    .color(palette.label_primary),
            )
            .child(
                text(theme.tr(
                    "Compute on demand to avoid spawning an offscreen GPU on startup.",
                    "按需执行离屏像素对账，避免启动时额外占用显存。",
                ))
                .font(MacTypography::style(MacTextRole::Caption1, false))
                .color(palette.label_secondary)
                .wrap(),
            )
            .child(
                MacButton::new(theme.tr("Run Pixel Audit", "运行定量对账"))
                    .key(format!("bench-run-audit-{kind:?}"))
                    .size(ControlSize::Small)
                    .on_press_tx(move |s: &mut StudioState, tx: &mut Tx| {
                        let _ = compute_pixel_diff(kind, &s.theme, seg_style);
                        tx.instant();
                    })
                    .build(theme),
            ),
    };

    col()
        .key(format!("bench-metrics-card-{kind:?}"))
        .grow(1.0)
        .min_w(210.0)
        .max_w(320.0)
        .min_h(card_h)
        .mt(20.0)
        .padding(14.0)
        .radius(12.0)
        .continuous_corners()
        .fill(bg)
        .border(theme.hairline_dip(), border)
        .child(body)
}

/// Renders the primary 1:1 Figma Slice vs Rune Live Alignment Bench for `kind`.
#[allow(clippy::too_many_lines)]
pub fn build_alignment_bench(kind: BenchKind, state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    let (bw, bh) = kind.logical_size();
    let ref_res = load_figma_reference(kind, theme.dark);
    let seg_style = state.bench_segmented_style;

    let figma_view = |res: &Result<RefAsset, String>| -> El {
        match res {
            Ok(asset) => el()
                .key(format!("bench-figma-{:?}-{}", kind, theme.dark))
                .size(bw, bh)
                .pixels(&asset.pixels),
            Err(err) => el()
                .size(bw, bh)
                .fill(kind.board_bg(theme.dark))
                .center()
                .child(
                    text(format!("Figma PNG unavailable: {err}"))
                        .font(MacTypography::style(MacTextRole::Caption1, false))
                        .color(palette.label_secondary)
                        .wrap(),
                ),
        }
    };

    // Bench header strip: Figma node tag + one-click Dark/Light board polarity switch + mode tools.
    let mut controls_bar = row()
        .w_full()
        .gaps(12.0, 8.0)
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    text(kind.title(theme.language))
                        .font(MacTypography::single_line(MacTextRole::Title3, true))
                        .color(palette.label_primary),
                )
                .child(
                    MacBadge::new(kind.figma_node_tag(theme.dark))
                        .badge_style(BadgeStyle::Subtle)
                        .build(theme),
                ),
        );

    let board_labels = [
        theme.tr("Dark (#1E1E1E)", "暗色 (#1E1E1E)"),
        theme.tr("Light (#F8F7F4)", "亮色 (#F8F7F4)"),
    ];
    let mut right_tools = row()
        .gap(10.0)
        .center_y()
        .child(
            MacSegmentedControl::new(&board_labels, Some(usize::from(!theme.dark)))
                .key("bench-board-polarity-seg")
                .size(ControlSize::Small)
                .on_select(|s: &mut StudioState, idx| {
                    s.set_dark(idx == 0);
                })
                .build(theme),
        );
    if state.compare_mode == CompareMode::OnionSkin {
        let pct = (state.onion_opacity * 100.0).round() as i32;
        right_tools = right_tools
            .child(
                text(format!("{} {pct}%", theme.tr("Figma Overlay", "原厂叠图")))
                    .font(MacTypography::single_line(MacTextRole::Caption1, true).tabular_nums())
                    .color(palette.label_secondary),
            )
            .child(
                MacSlider::new("bench-onion-opacity", state.onion_opacity)
                    .label(theme.tr("Figma Overlay Opacity", "原厂叠图透明度"))
                    .hide_label()
                    .size(ControlSize::Small)
                    .width(120.0)
                    .on_change(|s: &mut StudioState, v, _| {
                        s.onion_opacity = v.clamp(0.0, 1.0);
                    })
                    .build(theme),
            );
    }
    if kind == BenchKind::Sliders && state.compare_mode == CompareMode::SideBySide {
        let strip_idx = usize::from(state.bench_sliders_full);
        let strip_labels = [
            theme.tr("Active Rows (1140×228)", "活跃行聚焦 (1140×228)"),
            theme.tr("Full Matrix (1140×650)", "完整 95 控件 (1140×650)"),
        ];
        right_tools = right_tools.child(
            MacSegmentedControl::new(&strip_labels, Some(strip_idx))
                .key("bench-sliders-strip-toggle")
                .size(ControlSize::Small)
                .on_select(|s: &mut StudioState, idx| {
                    s.bench_sliders_full = idx == 1;
                })
                .build(theme),
        );
    }
    if kind == BenchKind::Segmented {
        let style_idx = if seg_style == SegmentedStyle::Accent {
            0
        } else {
            1
        };
        let style_labels = [
            theme.tr("Accent (Figma 207:14492)", "强调蓝 (原厂切片)"),
            theme.tr("Elevated (Standard Capsule)", "悬浮胶囊 (常规默认)"),
        ];
        right_tools = right_tools.child(
            MacSegmentedControl::new(&style_labels, Some(style_idx))
                .key("bench-seg-style-toggle")
                .size(ControlSize::Small)
                .on_select(|s: &mut StudioState, idx| {
                    s.bench_segmented_style = if idx == 0 {
                        SegmentedStyle::Accent
                    } else {
                        SegmentedStyle::Elevated
                    };
                })
                .build(theme),
        );
    }
    controls_bar = controls_bar.child(right_tools);

    // Main comparison body across the 3 exact modes.
    let body = match state.compare_mode {
        CompareMode::SideBySide => {
            let sbs_h = if kind == BenchKind::Sliders && !state.bench_sliders_full {
                228.0
            } else {
                bh
            };
            let left = framed_board(
                theme.tr(
                    "Figma Official Ground Truth (4x -> 2x WebGPU PNG)",
                    "Figma 原厂基准图（figma-native 4x 切片）",
                ),
                (bw, sbs_h),
                theme.dark,
                figma_view(&ref_res),
            );
            let right = framed_board(
                theme.tr(
                    "Rune Live Native Render (1:1 Same Size & Background)",
                    "Rune 实时原生渲染（1:1 同尺寸同底色）",
                ),
                (bw, sbs_h),
                theme.dark,
                build_specimen(kind, theme, seg_style),
            );
            if bw > 500.0 {
                // Wide boards (`Sliders 1140×228` Active Focus or `1140×650` Full) stack vertically
                // at true 100% 1:1 scale so every column aligns straight down with zero downscaling!
                col().gap(8.0).items_start().child(left).child(right)
            } else {
                row()
                    .w_full()
                    .gaps(14.0, 14.0)
                    .flex_wrap()
                    .items_start()
                    .child(left)
                    .child(right)
                    .child(build_metrics_side_card(kind, theme, seg_style, sbs_h, false))
            }
        }
        CompareMode::OnionSkin => {
            let overlay = figma_view(&ref_res)
                .absolute(0.0, 0.0)
                .layer_opacity(state.onion_opacity.clamp(0.0, 1.0))
                .a11y_hidden();
            let stacked = el()
                .key(format!("bench-onion-stack-{kind:?}"))
                .size(bw, bh)
                .child(build_specimen(kind, theme, seg_style))
                .child(overlay);
            let pct = (state.onion_opacity * 100.0).round() as i32;
            let main_card = framed_board(
                &format!(
                    "{} ({pct}% Figma over 100% Rune Live)",
                    theme.tr("Onion-Skin 1:1 Overlay", "1:1 叠图对账")
                ),
                (bw, bh),
                theme.dark,
                stacked,
            );
            if bw <= 500.0 {
                let live_side = framed_board(
                    theme.tr("Rune Live (100% Unobscured)", "Rune 实时原图（无遮挡）"),
                    (bw, bh),
                    theme.dark,
                    build_specimen(kind, theme, seg_style),
                );
                row()
                    .w_full()
                    .gaps(14.0, 14.0)
                    .flex_wrap()
                    .items_start()
                    .child(main_card)
                    .child(live_side)
                    .child(build_metrics_side_card(kind, theme, seg_style, bh, false))
            } else {
                main_card
            }
        }
        CompareMode::PixelDiff => match compute_pixel_diff(kind, theme, seg_style) {
            Ok(diff) => {
                let stats_bar = row()
                    .gaps(10.0, 6.0)
                    .flex_wrap()
                    .items_center()
                    .child(
                        MacBadge::new(format!("MAE: {:.2} LSB", diff.stats.mae_lsb))
                            .badge_style(if diff.stats.mae_lsb < 4.0 {
                                BadgeStyle::Success
                            } else if diff.stats.mae_lsb <= 10.0 {
                                BadgeStyle::Warning
                            } else {
                                BadgeStyle::Destructive
                            })
                            .build(theme),
                    )
                    .child(
                        MacBadge::new(format!("RMSE: {:.2} LSB", diff.stats.rmse_lsb))
                            .badge_style(BadgeStyle::Neutral)
                            .build(theme),
                    )
                    .child(
                        MacBadge::new(format!(
                            "{}: {:.2}%",
                            theme.tr("> 2 LSB Diff", "> 2 LSB 差异"),
                            diff.stats.over_2_lsb_pct
                        ))
                        .badge_style(BadgeStyle::Subtle)
                        .build(theme),
                    )
                    .child(
                        MacBadge::new(format!(
                            "{}: {:.1}%",
                            theme.tr("<= 8 LSB Match", "<= 8 LSB 吻合率"),
                            diff.stats.within_8_pct
                        ))
                        .badge_style(BadgeStyle::Success)
                        .build(theme),
                    )
                    .child(
                        text(theme.tr(
                            "Scale: Black = Exact · Cyan = AA · Amber/Red = |Figma − Rune| × 5.0 Drift",
                            "色标：黑=零误差 · 青=亚像素抗锯齿 · 黄/红=|原厂 − Rune| × 5.0 偏移高亮",
                        ))
                        .font(MacTypography::single_line(MacTextRole::Caption2, false))
                        .color(palette.label_secondary),
                    );

                let heatmap = framed_board(
                    theme.tr(
                        "Pixel Diff Heatmap: |Figma − Rune| × 5.0",
                        "像素误差热力图：|Figma − Rune| × 5.0",
                    ),
                    (bw, bh),
                    theme.dark,
                    el().key(format!("bench-diff-img-{kind:?}"))
                        .size(bw, bh)
                        .pixels(&diff.pixels),
                );
                let live_ref = framed_board(
                    theme.tr("Rune Live Render", "Rune 实时渲染"),
                    (bw, bh),
                    theme.dark,
                    build_specimen(kind, theme, seg_style),
                );
                let boards = if bw > 500.0 {
                    col().gap(14.0).items_start().child(heatmap).child(live_ref)
                } else {
                    row()
                        .w_full()
                        .gaps(14.0, 14.0)
                        .flex_wrap()
                        .items_start()
                        .child(heatmap)
                        .child(live_ref)
                        .child(build_metrics_side_card(kind, theme, seg_style, bh, true))
                };
                col().w_full().gap(10.0).items_start().child(stats_bar).child(boards)
            }
            Err(err) => text(format!("Pixel Diff unavailable: {err}"))
                .font(MacTypography::style(MacTextRole::Callout, false))
                .color(palette.label_secondary),
        },
    };

    let card_bg = if theme.reduce_transparency {
        theme.surface_fill()
    } else if theme.dark {
        srgb_rgba(22, 24, 32, 0.82)
    } else {
        srgb_rgba(255, 255, 255, 0.88)
    };
    let card_border = if theme.dark {
        Color::WHITE.alpha(0.12)
    } else {
        Color::BLACK.alpha(0.10)
    };

    col()
        .key(format!("alignment-bench-card-{kind:?}"))
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .radius(16.0)
        .continuous_corners()
        .fill(card_bg)
        .border(theme.hairline_dip(), card_border)
        .child(controls_bar)
        .child(body)
}

static DIAGONAL_STRIPES_DARK: OnceLock<Pixels> = OnceLock::new();
static DIAGONAL_STRIPES_LIGHT: OnceLock<Pixels> = OnceLock::new();

/// Generates a crisp procedural 45° high-contrast diagonal colored-stripe + horizontal centerline +
/// subtle checkerboard optical testbed texture so horizontal capsule edges (`n = (0, ±1)`) and
/// curved end caps both produce unmistakable Lip/Convex S-curve bending and RGB dispersion.
fn diagonal_refraction_pixels(dark: bool) -> &'static Pixels {
    let slot = if dark {
        &DIAGONAL_STRIPES_DARK
    } else {
        &DIAGONAL_STRIPES_LIGHT
    };
    slot.get_or_init(|| {
        let w = 1024u32;
        let h = 112u32;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let palette: [[u8; 3]; 5] = [
            [0, 136, 255],   // Apple Blue
            [255, 55, 95],   // Apple Pink/Red
            [48, 209, 88],   // Apple Green
            [255, 159, 10],  // Apple Orange
            [191, 90, 242],  // Apple Purple
        ];
        let mid_y = h / 2;
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                // Subtle 8px checkerboard foundation
                let chk = ((x / 8) ^ (y / 8)) & 1;
                let (mut r, mut g, mut b): (f32, f32, f32) = if dark {
                    if chk == 0 {
                        (18.0, 21.0, 30.0)
                    } else {
                        (26.0, 30.0, 42.0)
                    }
                } else if chk == 0 {
                    (244.0, 246.0, 251.0)
                } else {
                    (230.0, 234.0, 244.0)
                };

                // High-contrast 45° diagonal colored bands (period = 32px, stripe width = 10px)
                let diag = (x + y) % 32;
                if diag < 10 {
                    let band = ((x + y) / 32) as usize % palette.len();
                    let [cr, cg, cb] = palette[band];
                    let mix_w = if dark { 0.72 } else { 0.62 };
                    r = r * (1.0 - mix_w) + f32::from(cr) * mix_w;
                    g = g * (1.0 - mix_w) + f32::from(cg) * mix_w;
                    b = b * (1.0 - mix_w) + f32::from(cb) * mix_w;
                }

                // Crisp horizontal 2px centerline + secondary ±18px horizontal rulers so pure
                // vertical refraction (top/bottom long edges of horizontal capsules!) bends visibly!
                if y.abs_diff(mid_y) <= 1 {
                    let line_w = if y == mid_y { 0.88 } else { 0.42 };
                    let target = if dark { 255.0 } else { 20.0 };
                    r = r * (1.0 - line_w) + target * line_w;
                    g = g * (1.0 - line_w) + target * line_w;
                    b = b * (1.0 - line_w) + target * line_w;
                } else if y.abs_diff(mid_y.saturating_sub(18)) == 0
                    || y.abs_diff(mid_y + 18) == 0
                {
                    let line_w = 0.48;
                    let target = if dark { 235.0 } else { 32.0 };
                    r = r * (1.0 - line_w) + target * line_w;
                    g = g * (1.0 - line_w) + target * line_w;
                    b = b * (1.0 - line_w) + target * line_w;
                }

                buf[idx] = r.round().clamp(0.0, 255.0) as u8;
                buf[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
                buf[idx + 2] = b.round().clamp(0.0, 255.0) as u8;
                buf[idx + 3] = 255;
            }
        }
        let px = Pixels::new();
        set_mipmapped_rgba(&px, w, h, buf);
        px
    })
}

/// Interactive 2-pass `wgpu` Liquid Glass Refraction & Behavior Sandbox directly beneath each
/// Phase A 1:1 bench: caption labels sit strictly ABOVE the 45° diagonal-stripe + horizontal-ruler
/// optical track box (`stripe_top = label_bottom + 10px`, zero text-stripe collision).
#[allow(clippy::too_many_lines)]
pub fn build_refraction_sandbox(kind: BenchKind, state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let optical_bg = el()
        .key("refraction-test-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pixels(diagonal_refraction_pixels(theme.dark));

    let (caption_row, controls_row) = match kind {
        BenchKind::Switches => {
            let xl_theme = theme.with_size(ControlSize::ExtraLarge);
            let caps = row()
                .key("refraction-captions-switches")
                .w_full()
                .gaps(28.0, 6.0)
                .flex_wrap()
                .items_center()
                .child(
                    text(theme.tr(
                        "Interactive Drag & Flick (Hold to expand Lip Bezel)",
                        "交互跟手拖拽 / 惯性轻拂（按住膨胀 Lip Bezel 折射囊）",
                    ))
                    .font(MacTypography::single_line(MacTextRole::Caption1, true))
                    .color(palette.label_secondary),
                )
                .child(
                    text(theme.tr(
                        "Locked Lip Bezel MagnifyLens (45° Stripes + Horizontal Ruler)",
                        "锁定 Lip Bezel 全透折射透镜（45° 斜纹 + 水平基准线弯曲验证）",
                    ))
                    .font(MacTypography::single_line(MacTextRole::Caption1, true))
                    .color(palette.label_secondary),
                );

            let ctrls = row()
                .w_full()
                .gaps(32.0, 14.0)
                .flex_wrap()
                .center_y()
                .child(
                    row()
                        .gap(20.0)
                        .center_y()
                        .child(
                            MacSwitch::new(state.bench_live_switch)
                                .key("sandbox-sw-live-lg")
                                .label("Live Large Switch")
                                .hide_label()
                                .size(ControlSize::Large)
                                .on_toggle(|s: &mut StudioState| {
                                    s.bench_live_switch = !s.bench_live_switch;
                                })
                                .build(theme),
                        )
                        .child(
                            MacSwitch::new(state.bench_live_switch)
                                .key("sandbox-sw-live-xl")
                                .label("Live XL Switch")
                                .hide_label()
                                .size(ControlSize::ExtraLarge)
                                .on_toggle(|s: &mut StudioState| {
                                    s.bench_live_switch = !s.bench_live_switch;
                                })
                                .build(&xl_theme),
                        ),
                )
                .child(
                    row()
                        .gap(28.0)
                        .center_y()
                        .child(
                            MacSwitch::new(false)
                                .key("sandbox-sw-lens-off")
                                .label("Locked Lens Off Switch")
                                .hide_label()
                                .size(ControlSize::ExtraLarge)
                                .state(ControlState::Pressed)
                                .build(&xl_theme),
                        )
                        .child(
                            MacSwitch::new(true)
                                .key("sandbox-sw-lens-on")
                                .label("Locked Lens On Switch")
                                .hide_label()
                                .size(ControlSize::ExtraLarge)
                                .state(ControlState::Pressed)
                                .build(&xl_theme),
                        ),
                );
            (caps, ctrls)
        }
        BenchKind::Sliders => {
            let lg_theme = theme.with_size(ControlSize::Large);
            let glass_panel = apply_elevation_shadow(
                apply_liquid_glass(
                    col()
                        .key("sandbox-floating-glass-panel")
                        .size(196.0, 68.0)
                        .padding(10.0)
                        .justify_center()
                        .gap(2.0)
                        .radius(16.0)
                        .child(
                            text(theme.tr("2-Pass Liquid Glass", "双 Pass 实景折射玻璃"))
                                .font(MacTypography::single_line(MacTextRole::Headline, false))
                                .color(palette.label_primary),
                        )
                        .child(
                            text(theme.tr("Refracts 45° stripes + ruler", "45° 斜纹与水平线折射实测"))
                                .font(MacTypography::single_line(MacTextRole::Caption1, false))
                                .color(palette.label_secondary),
                        ),
                    GlassTier::MediumLarge,
                    theme,
                )
                .radius(16.0),
                FloatingElevation::Popover,
                theme.dark,
            );

            let caps = row()
                .key("refraction-captions-sliders")
                .w_full()
                .gaps(28.0, 6.0)
                .flex_wrap()
                .items_center()
                .child(
                    text(theme.tr(
                        "Live Drag (Hold -> Convex Squircle Lens) · Locked Convex Lens Over Blue Track + Ticks",
                        "实时拖拽（按住触发 Convex 透镜）· 锁定玻璃透镜（蓝轨鱼眼扩张 + 刻度水滴拉伸）",
                    ))
                    .font(MacTypography::single_line(MacTextRole::Caption1, true))
                    .color(palette.label_secondary),
                );

            let ctrls = row()
                .w_full()
                .gaps(24.0, 10.0)
                .flex_wrap()
                .center_y()
                .child(
                    MacSlider::new("sandbox-sl-live", state.bench_live_slider)
                        .size(ControlSize::Large)
                        .label("Live Slider")
                        .hide_label()
                        .width(210.0)
                        .on_change(|s: &mut StudioState, v, _| {
                            s.bench_live_slider = v;
                        })
                        .build(&lg_theme),
                )
                .child(
                    MacSlider::new("sandbox-sl-locked-ticked", state.bench_live_slider_ticked)
                        .size(ControlSize::Large)
                        .label("Locked Ticked Slider")
                        .hide_label()
                        .mode(SliderMode::CenterBiasedTicked { count: 9 })
                        .state(ControlState::Pressed)
                        .dragging(true)
                        .width(220.0)
                        .on_change(|s: &mut StudioState, v, _| {
                            s.bench_live_slider_ticked = v;
                        })
                        .build(&lg_theme),
                )
                .child(glass_panel);
            (caps, ctrls)
        }
        BenchKind::Segmented => {
            let elev_items = [
                theme.tr("Day", "日"),
                theme.tr("Week", "周"),
                theme.tr("Month", "月"),
                theme.tr("Year", "年"),
            ];
            let acc_items = ["Mini", "Small", "Med", "Large", "XL"];
            let caps = row()
                .key("refraction-captions-segmented")
                .w_full()
                .gaps(24.0, 6.0)
                .flex_wrap()
                .items_center()
                .child(
                    text(theme.tr(
                        "Elevated Style (Default Capsule + Auto-Hide Dividers) · Accent Style (Figma 207:14492)",
                        "Elevated 常规默认态（凸起胶囊 + 分割线自动消隐）· Accent 强调态（Figma 207:14492）",
                    ))
                    .font(MacTypography::single_line(MacTextRole::Caption1, true))
                    .color(palette.label_secondary),
                );
            let ctrls = row()
                .w_full()
                .gaps(24.0, 10.0)
                .flex_wrap()
                .center_y()
                .child(
                    MacSegmentedControl::new(&elev_items, Some(state.bench_live_seg))
                        .key("sandbox-seg-elevated")
                        .style(SegmentedStyle::Elevated)
                        .size(ControlSize::Medium)
                        .width(260.0)
                        .on_select(|s: &mut StudioState, idx| {
                            s.bench_live_seg = idx;
                        })
                        .build(theme),
                )
                .child(
                    MacSegmentedControl::new(&acc_items, Some(2))
                        .key("sandbox-seg-accent")
                        .style(SegmentedStyle::Accent)
                        .size(ControlSize::Medium)
                        .width(270.0)
                        .build(theme),
                );
            (caps, ctrls)
        }
    };

    let border = if theme.dark {
        Color::WHITE.alpha(0.14)
    } else {
        Color::BLACK.alpha(0.10)
    };

    col()
        .key(format!("refraction-sandbox-{kind:?}"))
        .w_full()
        .gap(10.0)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    text(theme.tr(
                        "2-Pass wgpu Optical Refraction & Live Interaction Testbed",
                        "双 Pass wgpu 真实折射与实时交互验证槽",
                    ))
                    .font(MacTypography::single_line(MacTextRole::Headline, false))
                    .color(palette.label_primary),
                )
                .child(caption_row),
        )
        .child(
            el().key("refraction-stripe-track-box")
                .w_full()
                .h(96.0)
                .radius(14.0)
                .clip_rounded(14.0)
                .border(theme.hairline_dip(), border)
                .child(optical_bg)
                .child(
                    row()
                        .w_full()
                        .h_full()
                        .px(20.0)
                        .center_y()
                        .child(controls_row),
                ),
        )
}

//! `macos-kit-studio` — Interactive macOS 27 (Liquid Glass) Component Workbench & Motion Lab.
//!
//! Pure Rune + `macos-kit` workbench (`#![forbid(unsafe_code)]`, zero Win32 deps, zero PNG assets).

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

mod app_host;
mod bench;
mod cli;
mod inspector;
mod pages;
mod snapshot_runner;
mod stage;
mod state;

use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
use rune::{App, AppSpec, ColorScheme, Titlebar};

pub use app_host::studio_view;
pub use cli::{StudioCliConfig, build_initial_state, parse_cli_args};
pub use snapshot_runner::render_snapshot_to_png;

use app_host::{on_modifiers_changed, on_poll_state};
use state::{STUDIO_TOPBAR_HEIGHT_DIP, StudioState};

#[cfg(test)]
use std::fs::File;
#[cfg(test)]
use std::io::BufWriter;
#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use macos_kit::controls::SegmentedStyle;
#[cfg(test)]
use macos_kit::overlays::AlertLayout;
#[cfg(test)]
use macos_kit::tokens::glass::ScrollEdgeStyle;
#[cfg(test)]
use macos_kit::{ControlSize, MacLanguage};
#[cfg(test)]
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
#[cfg(test)]
use rune::{Env, Key, KeyEvent, Mods, Runtime};
#[cfg(test)]
use shell_ui::optical_lab::{
    LabBackdropKind, LabSpecimenKind, PopoverArrowAlign, PopoverArrowSide,
};
#[cfg(test)]
use snapshot_runner::{click_runtime_key, scroll_stage_runtime, scroll_target_runtime};
#[cfg(test)]
use state::{OverlayKind, STUDIO_SIDEBAR_WIDTH_DIP, StudioBackdrop, StudioPageId};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub(crate) const STUDIO_WINDOW_SIZE: (f32, f32) = (1440.0, 900.0);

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

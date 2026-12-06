use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::app_host::{on_poll_state, studio_view};
use crate::cli::{StudioCliConfig, build_initial_state};
use crate::state::StudioState;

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

pub(crate) fn click_runtime_key(rt: &mut Runtime<StudioState>, key: &str) -> Result<(), String> {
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

pub(crate) fn scroll_target_runtime(rt: &mut Runtime<StudioState>, key: &str, y_dip: f32) {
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

pub(crate) fn scroll_stage_runtime(rt: &mut Runtime<StudioState>, y_dip: f32) {
    scroll_target_runtime(rt, "studio-stage-scroll", y_dip);
}

fn trigger_overlay_action(rt: &mut Runtime<StudioState>, trig: &str) -> Result<(), String> {
    match trig {
        "menu" => click_runtime_key(rt, "ov-trig-menu")?,
        "popover" => click_runtime_key(rt, "ov-trig-popover")?,
        "alert" => click_runtime_key(rt, "ov-trig-alert")?,
        "save" | "save-dialog" => click_runtime_key(rt, "ov-trig-save")?,
        "sheet" => click_runtime_key(rt, "ov-trig-sheet")?,
        "tooltip" | "tip" => click_runtime_key(rt, "ov-trig-tooltip")?,
        "notification" | "notif" => click_runtime_key(rt, "ov-trig-notif")?,
        "hud" | "minihud" => click_runtime_key(rt, "ov-trig-hud")?,
        "notif+hud" | "notification+hud" | "notif-hud" | "notif-then-hud" | "both" => {
            click_runtime_key(rt, "ov-trig-notif")?;
            rt.frame(1.0 / 60.0);
            click_runtime_key(rt, "ov-trig-hud")?;
        }
        "popup" => click_runtime_key(rt, "inp-popup")?,
        "save-popup" => {
            click_runtime_key(rt, "ov-trig-save")?;
            rt.frame(1.0 / 60.0);
            click_runtime_key(rt, "modal-save-dialog::format-popup")?;
        }
        other => return Err(format!("unsupported --trigger-overlay '{other}'")),
    }
    Ok(())
}

fn run_snapshot_interactions(
    cfg: &StudioCliConfig,
    rt: &mut Runtime<StudioState>,
    renderer: &mut Renderer,
    gpu: &Gpu,
    target: &Offscreen,
) -> Result<(), String> {
    // 1. Optional interactive route-switch capture (`--switch-from <src> --page <dst>`):
    //    Pre-render `<src>` onto the SAME GPU offscreen target, click `sb-page-<dst>`, and step
    //    exactly 1 frame (Frame 1) to expose any stale backdrop ghosting or cross-fade!
    if cfg.switch_from.is_some() {
        if let Some(pre_y) = cfg.scroll_before_dip {
            scroll_stage_runtime(rt, pre_y);
        }
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, target, rt);
        let nav_key = format!("sb-page-{}", cfg.page.slug());
        click_runtime_key(rt, &nav_key)?;
        rt.frame(1.0 / 60.0);
    }

    // 2. Optional stage & named scroll container positioning before clicks / capture.
    if let Some(scroll_y) = cfg.scroll_y_dip {
        scroll_stage_runtime(rt, scroll_y);
    }
    if let Some(container_y) = cfg.container_scroll_y_dip {
        scroll_target_runtime(rt, "cont-scroll-viewport", container_y);
    }
    for (target_key, target_y) in &cfg.scroll_targets {
        scroll_target_runtime(rt, target_key, *target_y);
    }

    // 3. Repeatable real pointer clicks (`--click <key>` / `--click-xy <x>,<y>`) and key presses.
    for key in &cfg.click_keys {
        click_runtime_key(rt, key)?;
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
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, target, rt);
        trigger_overlay_action(rt, trig.as_str())?;
        rt.frame(0.0);
    }
    Ok(())
}

fn write_rgba_png(out_path: &Path, pw: u32, ph: u32, rgba: &[u8]) -> Result<(), String> {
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
        .write_image_data(rgba)
        .map_err(|e| format!("failed to write PNG pixels: {e}"))?;
    Ok(())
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

    run_snapshot_interactions(cfg, &mut rt, &mut renderer, &gpu, &target)?;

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

    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let rgba = target.read(&gpu.device);
    write_rgba_png(out_path, pw, ph, &rgba)?;

    Ok((pw, ph))
}

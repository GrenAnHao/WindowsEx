//! Read-only desktop diagnostic report collector, CLI `--dump-diag`, and bundle exporter.
//!
//! Aggregates display topology, `MonitorWindowMode` ecology, privacy-safe foreground window info
//! (zero window-title or clipboard reads), persistent/live settings, in-memory flight recorder
//! events, and tail excerpts from shell/freeze/crash logs into `%TEMP%\rune-mac-shell-diag.txt`.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use shell_win32::{
    ForegroundWindowDiag, MonitorEcologySnapshot, MonitorTopology, ScreenshotOverlayState,
    ShellSettings, ShellSettingsStore, atomic_write_text_file, copy_text_to_clipboard,
    crash_log_path, decode_settings_json, diagnostic_bundle_path, dropped_log_count,
    flush_shell_logger, log_event, log_file_path, log_warn, previous_log_file_path,
    query_active_screenshot_overlay, query_foreground_window_diag, query_window_ecology,
    recent_flight_recorder_lines,
};

use crate::state::ShellRuntime;
use crate::watchdog::freeze_log_path;

fn read_persisted_settings_readonly() -> ShellSettings {
    let Some(path) = ShellSettingsStore::default_path() else {
        return ShellSettings::default();
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return ShellSettings::default();
    };
    decode_settings_json(&raw).unwrap_or_default().normalized()
}

fn read_file_meta_and_tail(path: &Path, max_lines: usize) -> (Option<u64>, Vec<String>) {
    let Ok(meta) = fs::metadata(path) else {
        return (None, Vec::new());
    };
    let size = meta.len();
    let Ok(text) = fs::read_to_string(path) else {
        return (Some(size), Vec::new());
    };
    let all_lines: Vec<&str> = text.lines().collect();
    let skip = all_lines.len().saturating_sub(max_lines);
    let tail = all_lines.into_iter().skip(skip).map(str::to_string).collect();
    (Some(size), tail)
}

fn append_log_tail_section(out: &mut String, title: &str, path: &Path, max_lines: usize) {
    let (size_opt, tail) = read_file_meta_and_tail(path, max_lines);
    match size_opt {
        None => {
            let _ = writeln!(out, "-- {title}: {} (not present)", path.display());
        }
        Some(bytes) => {
            let _ = writeln!(out, "-- {title}: {} ({bytes} bytes)", path.display());
            if tail.is_empty() {
                let _ = writeln!(out, "   <empty>");
            } else {
                for line in tail {
                    let _ = writeln!(out, "   {line}");
                }
            }
        }
    }
}

struct DiagnosticSnapshot {
    topology: MonitorTopology,
    ecology: MonitorEcologySnapshot,
    foreground: Option<ForegroundWindowDiag>,
    capture: ScreenshotOverlayState,
    settings: ShellSettings,
}

impl DiagnosticSnapshot {
    fn capture(runtime: Option<&ShellRuntime>) -> Self {
        let own_hwnds = runtime.map(ShellRuntime::own_hwnds_vec).unwrap_or_default();
        Self {
            topology: MonitorTopology::enumerate_live(),
            ecology: query_window_ecology(&own_hwnds),
            foreground: query_foreground_window_diag(),
            capture: query_active_screenshot_overlay(&own_hwnds),
            settings: read_persisted_settings_readonly(),
        }
    }
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let lower_haystack = haystack.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut cursor = 0usize;
    for (idx, _) in lower_haystack.match_indices(&lower_needle) {
        if idx < cursor {
            continue;
        }
        out.push_str(&haystack[cursor..idx]);
        out.push_str(replacement);
        cursor = idx + lower_needle.len();
    }
    out.push_str(&haystack[cursor..]);
    out
}

fn redact_user_profile_with_prefix(input: &str, profile: &str) -> String {
    let trimmed = profile.trim().trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return input.to_string();
    }
    let pass1 = replace_ascii_case_insensitive(input, trimmed, "%USERPROFILE%");
    let fwd = trimmed.replace('\\', "/");
    if fwd != trimmed {
        replace_ascii_case_insensitive(&pass1, &fwd, "%USERPROFILE%")
    } else {
        pass1
    }
}

fn redact_user_profile_text(input: &str) -> String {
    let profile = std::env::var("USERPROFILE").unwrap_or_default();
    redact_user_profile_with_prefix(input, &profile)
}

/// Collects a complete, privacy-safe plain-text diagnostic report for the current desktop session.
pub fn collect_live_desktop_diagnostic_text(runtime: Option<&ShellRuntime>) -> String {
    let snap = DiagnosticSnapshot::capture(runtime);
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "=== rune-mac-shell diagnostic bundle ===");
    let _ = writeln!(
        out,
        "version={} pid={} bundle_path={}",
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        diagnostic_bundle_path().display()
    );

    let _ = writeln!(out, "\n[Monitors ({})]", snap.topology.len());
    for desc in snap.topology.monitors() {
        let m = desc.metrics;
        let mr = m.monitor_rect_px();
        let wr = m.work_rect_px;
        let _ = writeln!(
            out,
            "  hmon=0x{:x} primary={} dpi={} scale={:.2} rcMonitor=({},{},{},{}) rcWork=({},{},{},{})",
            desc.hmonitor,
            desc.is_primary,
            m.dpi,
            m.scale,
            mr.0,
            mr.1,
            mr.2,
            mr.3,
            wr.0,
            wr.1,
            wr.2,
            wr.3
        );
    }

    let _ = writeln!(
        out,
        "\n[Window Ecology] focused_fs_hmon={:?} occluded={:?}",
        snap.ecology
            .focused_fullscreen_monitor
            .map(|h| format!("0x{h:x}")),
        snap.ecology
            .occluded_monitors
            .iter()
            .map(|h| format!("0x{h:x}"))
            .collect::<Vec<_>>()
    );
    for (hmon, mode) in &snap.ecology.modes {
        let _ = writeln!(out, "  hmon=0x{hmon:x} mode={mode:?}");
    }

    let _ = writeln!(out, "\n[Foreground Window (Privacy-Safe)]");
    match &snap.foreground {
        Some(fg) => {
            let _ = writeln!(
                out,
                "  hwnd=0x{:x} hmon=0x{:x} zoomed={} exe={} class={} rect={:?}",
                fg.hwnd, fg.hmonitor, fg.is_zoomed, fg.exe_name, fg.class_name, fg.frame_rect
            );
        }
        None => {
            let _ = writeln!(out, "  <none>");
        }
    }

    let _ = writeln!(
        out,
        "\n[Capture Overlay] active={} primary_hwnd=0x{:x} is_topmost={} covered={:?}",
        snap.capture.active,
        snap.capture.primary_hwnd,
        snap.capture.is_topmost,
        snap.capture.covered_monitors
    );

    let persisted = &snap.settings;
    let _ = writeln!(
        out,
        "\n[Settings] schema={} lang={} dock_auto_hide={} dodge_maximized={} reserve_menubar_workarea={} reserve_dock_workarea={} dock_pos={} separate_spaces={} frosted_bar={} game_mode={} anim={:?} glass={:?} tray_on_demand={}",
        persisted.schema_version,
        persisted.language,
        persisted.dock_auto_hide,
        persisted.dodge_maximized,
        persisted.reserve_menubar_workarea,
        persisted.reserve_dock_workarea,
        persisted.dock_position.as_str(),
        persisted.separate_spaces,
        persisted.menubar_frosted_bar,
        persisted.game_mode,
        persisted.window_animation_style,
        persisted.glass_effect_style,
        persisted.tray_proxy_on_demand
    );

    if let Some(rt) = runtime {
        let wa = rt.current_workarea_policy();
        let _ = writeln!(
            out,
            "\n[Live Runtime] active_dock_hmon=0x{:x} dock_hidden={} dock_dodge_active={} effective_smart_dodge={} screenshot_yield={} workarea=(top={} bottom={} dock_hmon=0x{:x} dock_px={})",
            rt.active_dock_monitor(),
            rt.dock_currently_hidden
                .load(std::sync::atomic::Ordering::Acquire),
            rt.dock_dodge_active
                .load(std::sync::atomic::Ordering::Acquire),
            rt.effective_dock_smart_dodge(shell_ui::MaximizedDockPolicy::SmartDodge),
            rt.is_screenshot_yield_active(),
            wa.reserve_top_menubar,
            wa.reserve_bottom_dock,
            wa.dock_monitor_hmon,
            wa.dock_reserve_px
        );
        let _ = writeln!(
            out,
            "[Stability Counters] mm_reconcile_runs={} display_relayout_runs={} popover_opens={} popover_blank_recoveries={} surfaces=(sec_mb={} hi={} sec_dw={})",
            rt.mm_reconcile_run_count(),
            rt.display_relayout_run_count(),
            rt.popover_open_count(),
            rt.popover_blank_recovery_count(),
            rt.secondary_menubar_count(),
            rt.home_indicator_surface_count(),
            rt.secondary_desktop_widgets_surface_count()
        );
    }

    let rune_diags = collect_recent_rune_diag_lines(50);
    if !rune_diags.is_empty() {
        let _ = writeln!(out, "\n[Rune Diagnostics ({} lines)]", rune_diags.len());
        for line in &rune_diags {
            let _ = writeln!(out, "  {line}");
        }
    }

    let flight = recent_flight_recorder_lines(200);
    let _ = writeln!(
        out,
        "\n[Flight Recorder ({} lines, dropped={})]",
        flight.len(),
        dropped_log_count()
    );
    if flight.is_empty() {
        let _ = writeln!(out, "  <empty>");
    } else {
        for line in &flight {
            let _ = writeln!(out, "  {line}");
        }
    }

    let _ = writeln!(out, "\n[Disk Logs]");
    append_log_tail_section(&mut out, "current_log", &log_file_path(), 40);
    append_log_tail_section(&mut out, "previous_log", &previous_log_file_path(), 40);
    append_log_tail_section(&mut out, "freeze_log", &freeze_log_path(), 40);
    append_log_tail_section(&mut out, "crash_log", &crash_log_path(), 40);

    out
}

/// Builds a concise, privacy-safe GitHub Issue Markdown diagnostic summary with `%USERPROFILE%`
/// redacted, zero window-title reads, and zero clipboard reads.
pub fn format_github_issue_summary(runtime: Option<&ShellRuntime>) -> String {
    let snap = DiagnosticSnapshot::capture(runtime);
    let mut out = String::with_capacity(2048);
    let _ = writeln!(out, "### WindowsEx 反馈诊断摘要");
    let _ = writeln!(
        out,
        "- 版本 / PID: v{} (pid={})",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    let _ = writeln!(
        out,
        "- 完整诊断报告附件路径: `%TEMP%\\rune-mac-shell-diag.txt`"
    );
    let _ = writeln!(out, "- 显示器 ({}):", snap.topology.len());
    for desc in snap.topology.monitors() {
        let m = desc.metrics;
        let mr = m.monitor_rect_px();
        let wr = m.work_rect_px;
        let primary_tag = if desc.is_primary { " [主屏]" } else { "" };
        let _ = writeln!(
            out,
            "  - `0x{:x}`{} {}×{} @ {} DPI ({:.2}x) workarea=({},{},{},{})",
            desc.hmonitor,
            primary_tag,
            mr.2 - mr.0,
            mr.3 - mr.1,
            m.dpi,
            m.scale,
            wr.0,
            wr.1,
            wr.2,
            wr.3
        );
    }

    let mode_summary: Vec<String> = snap
        .ecology
        .modes
        .iter()
        .map(|(hmon, mode)| format!("0x{hmon:x}={mode:?}"))
        .collect();
    let _ = writeln!(
        out,
        "- 窗口生态: focused_fullscreen={} modes=[{}]",
        snap.ecology
            .focused_fullscreen_monitor
            .map_or_else(|| "none".to_string(), |h| format!("0x{h:x}")),
        mode_summary.join(", ")
    );

    match &snap.foreground {
        Some(fg) => {
            let _ = writeln!(
                out,
                "- 前台窗口 (已脱敏): exe={} class={} zoomed={}",
                fg.exe_name, fg.class_name, fg.is_zoomed
            );
        }
        None => {
            let _ = writeln!(out, "- 前台窗口 (已脱敏): <none>");
        }
    }

    let _ = writeln!(
        out,
        "- 录屏/截图遮罩: active={} topmost={} covered={:?}",
        snap.capture.active, snap.capture.is_topmost, snap.capture.covered_monitors
    );

    let s = &snap.settings;
    let _ = writeln!(
        out,
        "- 核心设置: dock_auto_hide={} dodge_maximized={} reserve_menubar_workarea={} reserve_dock_workarea={} separate_spaces={} menubar_frosted_bar={} game_mode={} anim={:?} glass={:?}",
        s.dock_auto_hide,
        s.dodge_maximized,
        s.reserve_menubar_workarea,
        s.reserve_dock_workarea,
        s.separate_spaces,
        s.menubar_frosted_bar,
        s.game_mode,
        s.window_animation_style,
        s.glass_effect_style
    );

    if let Some(rt) = runtime {
        let wa = rt.current_workarea_policy();
        let _ = writeln!(
            out,
            "- 实时运行态: active_dock_hmon=0x{:x} dock_hidden={} dock_dodge_active={} effective_smart_dodge={} screenshot_yield={} workarea=(top={} bottom={} dock_hmon=0x{:x} dock_px={})",
            rt.active_dock_monitor(),
            rt.dock_currently_hidden
                .load(std::sync::atomic::Ordering::Acquire),
            rt.dock_dodge_active
                .load(std::sync::atomic::Ordering::Acquire),
            rt.effective_dock_smart_dodge(shell_ui::MaximizedDockPolicy::SmartDodge),
            rt.is_screenshot_yield_active(),
            wa.reserve_top_menubar,
            wa.reserve_bottom_dock,
            wa.dock_monitor_hmon,
            wa.dock_reserve_px
        );
        let _ = writeln!(
            out,
            "- 稳定性计数: mm_reconcile={} display_relayout={} popover_opens={} popover_blank_recoveries={} surfaces=(sec_mb={} hi={} sec_dw={})",
            rt.mm_reconcile_run_count(),
            rt.display_relayout_run_count(),
            rt.popover_open_count(),
            rt.popover_blank_recovery_count(),
            rt.secondary_menubar_count(),
            rt.home_indicator_surface_count(),
            rt.secondary_desktop_widgets_surface_count()
        );
    }

    let rune_diags = collect_recent_rune_diag_lines(10);
    if !rune_diags.is_empty() {
        let _ = writeln!(out, "- GPU/渲染诊断 ({} 条):", rune_diags.len());
        for line in &rune_diags {
            let redacted = redact_user_profile_text(line);
            let _ = writeln!(out, "  - `{redacted}`");
        }
    }

    let events: Vec<String> = recent_flight_recorder_lines(30)
        .into_iter()
        .map(|line| redact_user_profile_text(&line))
        .collect();
    let _ = writeln!(out, "\n<details>");
    let _ = writeln!(
        out,
        "<summary>近期关键事件 (最近 {} 条，已脱敏)</summary>\n",
        events.len()
    );
    let _ = writeln!(out, "```text");
    if events.is_empty() {
        let _ = writeln!(out, "<empty>");
    } else {
        for line in &events {
            let _ = writeln!(out, "{line}");
        }
    }
    let _ = writeln!(out, "```");
    let _ = writeln!(out, "\n</details>");

    redact_user_profile_text(&out)
}

fn collect_recent_rune_diag_lines(max_lines: usize) -> Vec<String> {
    let matches: Vec<String> = recent_flight_recorder_lines(512)
        .into_iter()
        .filter(|line| line.contains("[EVENT:rune_diag]"))
        .collect();
    let skip = matches.len().saturating_sub(max_lines);
    matches.into_iter().skip(skip).collect()
}

/// Flushes buffered async logs and atomically writes the diagnostic bundle to
/// `%TEMP%\rune-mac-shell-diag.txt`.
pub fn export_diagnostic_bundle(runtime: Option<&ShellRuntime>) -> std::io::Result<PathBuf> {
    flush_shell_logger();
    let path = diagnostic_bundle_path();
    let content = collect_live_desktop_diagnostic_text(runtime);
    atomic_write_text_file(&path, &content, "rune-mac-shell-diag.txt").map_err(|err| {
        std::io::Error::other(format!("failed to export diagnostic bundle: {err}"))
    })?;
    Ok(path)
}

/// CLI handler for `--dump-diag`: prints the read-only desktop diagnostic report and writes
/// `%TEMP%\rune-mac-shell-diag.txt`.
pub fn run_dump_diag_cli() -> i32 {
    match export_diagnostic_bundle(None) {
        Ok(path) => {
            if let Ok(text) = fs::read_to_string(&path) {
                print!("{text}");
            }
            println!("\nExported diagnostic bundle to: {}", path.display());
            0
        }
        Err(err) => {
            eprintln!("[shell-app] --dump-diag failed: {err}");
            1
        }
    }
}

/// Opens Windows File Explorer highlighting `path` (or its parent directory if `path` is absent).
/// Never restarts or terminates `explorer.exe`.
pub fn reveal_file_in_explorer(path: &Path) {
    if path.exists() {
        let arg = format!("/select,{}", path.display());
        let _ = Command::new("explorer.exe").arg(arg).spawn();
    } else if let Some(parent) = path.parent() {
        let _ = Command::new("explorer.exe").arg(parent).spawn();
    }
}

/// Flushes async logs, writes the full diagnostic bundle, and reveals it in File Explorer.
pub fn export_issue_log_and_reveal(runtime: Option<&ShellRuntime>) -> std::io::Result<PathBuf> {
    match export_diagnostic_bundle(runtime) {
        Ok(path) => {
            log_event("diag", format!("exported_issue_log path={}", path.display()));
            reveal_file_in_explorer(&path);
            Ok(path)
        }
        Err(err) => {
            log_warn(format!("export issue log failed: {err}"));
            Err(err)
        }
    }
}

/// Flushes async logs and copies a redacted GitHub Issue Markdown diagnostic summary to the
/// Windows clipboard, returning the copied UTF-8 byte length.
pub fn copy_issue_summary_to_clipboard(runtime: Option<&ShellRuntime>) -> Result<usize, String> {
    flush_shell_logger();
    let summary = format_github_issue_summary(runtime);
    let bytes = summary.len();
    copy_text_to_clipboard(&summary).map_err(|err| {
        let msg = format!("copy issue summary to clipboard failed: {err}");
        log_warn(&msg);
        msg
    })?;
    log_event("diag", format!("copied_issue_summary bytes={bytes}"));
    Ok(bytes)
}

/// Asynchronously exports the full diagnostic bundle, reveals it in Explorer, and updates
/// the Settings window status banner on completion.
pub fn trigger_issue_log_export_async(runtime: &Arc<ShellRuntime>) {
    let rt = Arc::clone(runtime);
    crate::os_services::thread_pool::submit_mta(move || {
        let strings = rt.locale().strings();
        match export_issue_log_and_reveal(Some(&rt)) {
            Ok(_) => {
                rt.set_settings_diag_status(Some(strings.settings_diag_exported_status.to_string()));
            }
            Err(_) => {
                rt.set_settings_diag_status(Some(strings.settings_diag_failed_status.to_string()));
            }
        }
    });
}

/// Asynchronously copies the redacted GitHub Issue Markdown summary to the clipboard and
/// updates the Settings window status banner on completion.
pub fn trigger_issue_summary_copy_async(runtime: &Arc<ShellRuntime>) {
    let rt = Arc::clone(runtime);
    crate::os_services::thread_pool::submit_mta(move || {
        let strings = rt.locale().strings();
        match copy_issue_summary_to_clipboard(Some(&rt)) {
            Ok(_) => {
                rt.set_settings_diag_status(Some(strings.settings_diag_copied_status.to_string()));
            }
            Err(_) => {
                rt.set_settings_diag_status(Some(strings.settings_diag_failed_status.to_string()));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_and_export_diagnostic_bundle_succeeds_read_only() {
        let (rt, _w1, _w2, _w3, cleanup) =
            crate::state::tests::make_test_headless_runtime("diag_report");
        rt.record_mm_reconcile_run();
        rt.record_display_relayout_run();
        rt.record_popover_open();
        shell_win32::log_event("diag_test", "sample transition event");
        let text = collect_live_desktop_diagnostic_text(Some(&rt));
        assert!(text.contains("=== rune-mac-shell diagnostic bundle ==="));
        assert!(text.contains("[Monitors"));
        assert!(text.contains("[Window Ecology]"));
        assert!(text.contains("[Settings]"));
        assert!(text.contains("[Live Runtime]"));
        assert!(text.contains("[Stability Counters] mm_reconcile_runs=1 display_relayout_runs=1 popover_opens=1"));
        assert!(text.contains("sample transition event"));

        let out_path = export_diagnostic_bundle(Some(&rt)).expect("export bundle");
        assert!(out_path.exists());

        for p in cleanup {
            let _ = fs::remove_file(p);
        }
    }

    #[test]
    fn redact_user_profile_replaces_case_insensitively() {
        let sample = r"C:\Users\TestUser\AppData\Local\Temp\log.txt and c:/users/testuser/Desktop";
        let redacted = redact_user_profile_with_prefix(sample, r"C:\Users\TestUser");
        assert!(!redacted.contains("TestUser"));
        assert!(!redacted.contains("testuser"));
        assert_eq!(
            redacted,
            "%USERPROFILE%\\AppData\\Local\\Temp\\log.txt and %USERPROFILE%/Desktop"
        );
    }

    #[test]
    fn format_github_issue_summary_emits_redacted_markdown() {
        let (rt, _w1, _w2, _w3, cleanup) =
            crate::state::tests::make_test_headless_runtime("issue_summary");
        let profile = std::env::var("USERPROFILE").unwrap_or_default();
        if !profile.trim().is_empty() {
            shell_win32::log_event("diag_test", format!("sample path={profile}\\file.log"));
        } else {
            shell_win32::log_event("diag_test", "sample issue summary event");
        }
        shell_win32::log_event(
            "rune_diag",
            "severity=error code=gpu_uncaptured_error window=popover msg=sample shader error",
        );
        for i in 0..32 {
            shell_win32::log_event("diag_spacer", format!("spacer={i}"));
        }
        let md = format_github_issue_summary(Some(&rt));
        assert!(md.contains("### WindowsEx 反馈诊断摘要"));
        assert!(md.contains("- 显示器"));
        assert!(md.contains("- 核心设置:"));
        assert!(md.contains("- 实时运行态:"));
        assert!(md.contains("- 稳定性计数:"));
        assert!(md.contains("- GPU/渲染诊断"));
        assert!(md.contains("gpu_uncaptured_error"));
        assert!(md.contains("<details>"));
        assert!(md.contains("近期关键事件"));
        if !profile.trim().is_empty() {
            assert!(!md.to_ascii_lowercase().contains(&profile.to_ascii_lowercase()));
        }

        for p in cleanup {
            let _ = fs::remove_file(p);
        }
    }
}

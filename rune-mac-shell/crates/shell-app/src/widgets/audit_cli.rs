//! Headless widget audit & fault-simulation CLI (`--widget-audit <inspect|matrix|sim>`).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};
use rune::{Cx, El, Env, Runtime};
use shell_ui::UiLocale;
use shell_ui::widget_renderer::{
    CardRectDip, DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState,
    WIDGET_COLLISION_GAP_DIP, audit_widget_elements, desktop_widgets_view, find_merge_target_card,
    resolve_non_overlapping_position, resolve_widget_palette,
};
use shell_widget_ir::{
    TrapKind, WidgetAppearancePolicy, WidgetAuditReport, WidgetCompileError, WidgetHealthState,
    WidgetRenderMode, WidgetRuntimeTrap, WidgetSize, WidgetTree,
};
use shell_widgets::{
    CompiledWidget, HostLogBuffer, SandboxEvalRequest, SwrNetService, WidgetKvStore,
    builtin_widgets, compile_widget_source, eval_widget_sandboxed, find_builtin_source,
};

use super::controller::localized_widget_display_name;
use super::window_wire::sample_scene_telemetry_for_locale;

struct OffscreenGpuCtx {
    gpu: Gpu,
    renderer: Renderer,
}

impl OffscreenGpuCtx {
    fn try_new() -> Option<Self> {
        let gpu = Gpu::test_headless()?;
        let renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        Some(Self { gpu, renderer })
    }

    fn render_png(
        &mut self,
        rt: &mut Runtime<DesktopWidgetsState>,
        w_dip: f32,
        h_dip: f32,
        scale: f32,
        out_path: &Path,
    ) -> Result<String, String> {
        let pw = (w_dip * scale).round().max(1.0) as u32;
        let ph = (h_dip * scale).round().max(1.0) as u32;
        let target = Offscreen::new(&self.gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(
            &mut self.renderer,
            &self.gpu.device,
            &self.gpu.queue,
            &target,
            rt,
        );
        let rgba = target.read(&self.gpu.device);
        if let Some(parent) = out_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        write_png(out_path, pw, ph, &rgba).map_err(|e| format!("write_png: {e}"))?;
        Ok(out_path.to_string_lossy().to_string())
    }
}

/// Runs `--widget-audit <inspect|matrix|sim>` cleanly and returns the process exit code.
pub fn run_widget_audit_cli(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("matrix");
    match sub {
        "inspect" => run_inspect_cmd(&args[1..]),
        "matrix" => run_matrix_cmd(&args[1..]),
        "sim" => run_sim_cmd(&args[1..]),
        other => {
            eprintln!("unknown --widget-audit subcommand `{other}`; expected inspect | matrix | sim");
            2
        }
    }
}

struct InspectFlags {
    script: String,
    size: WidgetSize,
    mode: WidgetRenderMode,
    dark: bool,
    reduce_transparency: bool,
    lang: UiLocale,
    out_path: Option<String>,
    json: bool,
}

fn parse_inspect_flags(args: &[String]) -> InspectFlags {
    let mut flags = InspectFlags {
        script: "clock_calendar".to_string(),
        size: WidgetSize::Small,
        mode: WidgetRenderMode::FullColor,
        dark: true,
        reduce_transparency: false,
        lang: UiLocale::ZhCn,
        out_path: None,
        json: false,
    };
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--script" if i + 1 < args.len() => {
                flags.script = args[i + 1].clone();
                i += 2;
            }
            "--size" if i + 1 < args.len() => {
                if let Some(sz) = WidgetSize::from_str_id(&args[i + 1]) {
                    flags.size = sz;
                }
                i += 2;
            }
            "--mode" if i + 1 < args.len() => {
                if let Some(m) = WidgetRenderMode::from_str_id(&args[i + 1]) {
                    flags.mode = m;
                }
                i += 2;
            }
            "--dark" => {
                flags.dark = true;
                i += 1;
            }
            "--light" => {
                flags.dark = false;
                i += 1;
            }
            "--rt" | "--reduce-transparency" => {
                flags.reduce_transparency = true;
                i += 1;
            }
            "--lang" if i + 1 < args.len() => {
                if let Some(loc) = UiLocale::from_code(&args[i + 1]) {
                    flags.lang = loc;
                }
                i += 2;
            }
            "--out" if i + 1 < args.len() => {
                flags.out_path = Some(args[i + 1].clone());
                i += 2;
            }
            "--json" => {
                flags.json = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    flags
}

fn run_inspect_cmd(args: &[String]) -> i32 {
    let flags = parse_inspect_flags(args);
    let mut gpu_ctx = if flags.out_path.is_some() {
        OffscreenGpuCtx::try_new()
    } else {
        None
    };

    let report = evaluate_single_widget_audit(
        AuditEvalSpec {
            script_arg: &flags.script,
            size: flags.size,
            mode: flags.mode,
            dark: flags.dark,
            reduce_transparency: flags.reduce_transparency,
            locale: flags.lang,
            png_out: flags.out_path.as_deref().map(Path::new),
        },
        gpu_ctx.as_mut(),
    );

    if flags.json {
        if let Ok(json) = serde_json::to_string_pretty(&report) {
            println!("{json}");
        }
    } else {
        println!(
            "inspect script={} size={} mode={} lang={} passed={} issues={} render_us={}",
            report.script,
            report.size.as_str_id(),
            report.mode.as_str_id(),
            flags.lang.code(),
            report.passed,
            report.ui_issues.len(),
            report.render_us
        );
    }

    if report.passed { 0 } else { 1 }
}

fn run_matrix_cmd(args: &[String]) -> i32 {
    let mut out_dir: Option<String> = None;
    let mut lang = UiLocale::ZhCn;
    let mut json = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--out" if i + 1 < args.len() => {
                out_dir = Some(args[i + 1].clone());
                i += 2;
            }
            "--lang" if i + 1 < args.len() => {
                if let Some(loc) = UiLocale::from_code(&args[i + 1]) {
                    lang = loc;
                }
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            _ => i += 1,
        }
    }

    let mut gpu_ctx = if out_dir.is_some() {
        OffscreenGpuCtx::try_new()
    } else {
        None
    };

    let variants = [
        ("dark", WidgetRenderMode::FullColor, true, false),
        ("light", WidgetRenderMode::FullColor, false, false),
        ("rt", WidgetRenderMode::FullColor, true, true),
        ("vibrant_dark", WidgetRenderMode::Vibrant, true, false),
        ("vibrant_light", WidgetRenderMode::Vibrant, false, false),
        ("clear_dark", WidgetRenderMode::Clear, true, false),
        ("clear_light", WidgetRenderMode::Clear, false, false),
        ("tinted_dark", WidgetRenderMode::Tinted, true, false),
        ("tinted_light", WidgetRenderMode::Tinted, false, false),
    ];

    let mut reports = Vec::new();
    for spec in builtin_widgets() {
        let sizes = compile_widget_source(spec.filename, spec.id, spec.source, false, None)
            .map(|c| c.manifest.supported_sizes.clone())
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![spec.default_size]);
        for sz in sizes {
            for (tag, mode, dark, rt_trans) in variants {
                let png_path = out_dir.as_ref().map(|dir| {
                    Path::new(dir).join(format!("{}_{}_{}.png", spec.id, sz.as_str_id(), tag))
                });
                let rep = evaluate_single_widget_audit(
                    AuditEvalSpec {
                        script_arg: spec.id,
                        size: sz,
                        mode,
                        dark,
                        reduce_transparency: rt_trans,
                        locale: lang,
                        png_out: png_path.as_deref(),
                    },
                    gpu_ctx.as_mut(),
                );
                reports.push(rep);
            }
        }
    }

    let total = reports.len();
    let passed = reports.iter().filter(|r| r.passed).count();
    let failed = total.saturating_sub(passed);

    if json {
        let summary = serde_json::json!({
            "lang": lang.code(),
            "total": total,
            "passed": passed,
            "failed": failed,
            "reports": reports,
        });
        if let Ok(text) = serde_json::to_string_pretty(&summary) {
            println!("{text}");
        }
    } else {
        println!("matrix lang={} total={total} passed={passed} failed={failed}", lang.code());
        for rep in reports.iter().filter(|r| !r.passed) {
            eprintln!(
                "  FAIL script={} size={:?} mode={:?} dark={} compile_err={} trap={:?} issues={:?}",
                rep.script,
                rep.size,
                rep.mode,
                rep.dark,
                rep.compile_errors.len(),
                rep.runtime_trap,
                rep.ui_issues
            );
        }
    }

    if failed == 0 { 0 } else { 1 }
}

fn load_widget_source_for_cli(script_arg: &str) -> Result<String, String> {
    if let Some(src) = find_builtin_source(script_arg) {
        return Ok(src.to_string());
    }
    fs::read_to_string(script_arg)
        .map_err(|e| format!("unable to locate built-in or file script `{script_arg}`: {e}"))
}

struct AuditEvalSpec<'a> {
    script_arg: &'a str,
    size: WidgetSize,
    mode: WidgetRenderMode,
    dark: bool,
    reduce_transparency: bool,
    locale: UiLocale,
    png_out: Option<&'a Path>,
}

fn failed_audit_report(
    spec: &AuditEvalSpec<'_>,
    render_us: u64,
    compile_errors: Vec<WidgetCompileError>,
    runtime_trap: Option<WidgetRuntimeTrap>,
) -> WidgetAuditReport {
    WidgetAuditReport {
        script: spec.script_arg.to_string(),
        size: spec.size,
        mode: spec.mode,
        dark: spec.dark,
        reduce_transparency: spec.reduce_transparency,
        render_us,
        compile_errors,
        runtime_trap,
        ui_issues: Vec::new(),
        element_count: 0,
        png_path: None,
        passed: false,
    }
}

fn evaluate_single_widget_audit(
    spec: AuditEvalSpec<'_>,
    gpu_ctx: Option<&mut OffscreenGpuCtx>,
) -> WidgetAuditReport {
    let source = match load_widget_source_for_cli(spec.script_arg) {
        Ok(s) => s,
        Err(msg) => {
            return failed_audit_report(
                &spec,
                0,
                vec![WidgetCompileError {
                    file: spec.script_arg.to_string(),
                    line: 1,
                    col: 1,
                    message: msg,
                    snippet_lines: Vec::new(),
                }],
                None,
            );
        }
    };

    let log_buf = HostLogBuffer::new(true);
    let compiled =
        match compile_widget_source(spec.script_arg, spec.script_arg, &source, true, Some(&log_buf)) {
            Ok(c) => c,
            Err(errs) => return failed_audit_report(&spec, 0, errs, None),
        };

    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let mut tel_val = sample_scene_telemetry_for_locale(spec.locale);
    tel_val.dark_mode = spec.dark;
    tel_val.reduce_transparency = spec.reduce_transparency;
    let tel = Arc::new(tel_val);
    let res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled,
        instance_id: 1,
        generation: 1,
        size: spec.size,
        dev_mode: true,
        stress_once: None,
        telemetry: tel,
        settings: Arc::new(BTreeMap::new()),
        kv_store: kv,
        net_service: net,
        logs: log_buf,
        action_slot: None,
    });

    if let Some(trap) = res.trap {
        return failed_audit_report(&spec, res.render_us, Vec::new(), Some(trap));
    }

    let Some(tree) = res.tree else {
        return failed_audit_report(&spec, res.render_us, Vec::new(), None);
    };

    render_and_audit_widget_tree(&spec, &compiled, res.render_us, tree, gpu_ctx)
}

fn render_and_audit_widget_tree(
    spec: &AuditEvalSpec<'_>,
    compiled: &CompiledWidget,
    render_us: u64,
    tree: WidgetTree,
    gpu_ctx: Option<&mut OffscreenGpuCtx>,
) -> WidgetAuditReport {
    let AuditEvalSpec {
        script_arg,
        size,
        mode,
        dark,
        reduce_transparency,
        locale,
        png_out,
    } = *spec;

    let (cw, ch) = size.dimensions_dip();
    let pad = 16.0;
    let win_w = cw + pad * 2.0;
    let win_h = ch + pad * 2.0;

    let mut state = DesktopWidgetsState::new([0.0, 0.0, win_w, win_h], dark, reduce_transparency);
    state.appearance_policy = WidgetAppearancePolicy::AlwaysFullColor;
    state.locale = locale;
    state.cards.push(DesktopWidgetCardView {
        card_id: 1,
        x_dip: pad,
        y_dip: pad,
        size,
        mode_override: Some(mode),
        smart_rotate_enabled: false,
        active_index: 0,
        entries: vec![DesktopWidgetItemView {
            instance_id: 1,
            widget_id: compiled.manifest.id.clone(),
            display_name: localized_widget_display_name(
                &compiled.manifest.id,
                Some(&compiled.manifest.name),
                locale,
            ),
            enabled: true,
            tree: Some(tree.clone()),
            health: WidgetHealthState::Ok { render_us },
            ui_issues: Vec::new(),
        }],
    });

    let mut rt = Runtime::new(
        state,
        |s: &DesktopWidgetsState, cx: &mut Cx<DesktopWidgetsState>| -> El {
            desktop_widgets_view(s, cx)
        },
        (win_w, win_h),
        Env::new(dark, 2.0),
    );
    rt.frame(0.0);
    let els = rt.elements();

    let palette = resolve_widget_palette(
        &tree.background,
        mode,
        dark,
        reduce_transparency,
        false,
        false,
    );
    let ui_issues =
        audit_widget_elements([pad, pad, cw, ch], size, palette.effective_bg_rgb, &tree, &els);
    let element_count = els.len();

    let mut png_path = None;
    if let (Some(path), Some(ctx)) = (png_out, gpu_ctx) {
        png_path = ctx.render_png(&mut rt, win_w, win_h, 2.0, path).ok();
    }

    let passed = ui_issues.is_empty();
    WidgetAuditReport {
        script: script_arg.to_string(),
        size,
        mode,
        dark,
        reduce_transparency,
        render_us,
        compile_errors: Vec::new(),
        runtime_trap: None,
        ui_issues,
        element_count,
        png_path,
        passed,
    }
}

fn run_sim_cmd(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let tel = Arc::new(sample_scene_telemetry_for_locale(UiLocale::ZhCn));
    let log_buf = HostLogBuffer::new(true);

    let syntax_ok = compile_widget_source(
        "bad_syntax",
        "bad_syntax",
        "pub fn broken( { ???",
        true,
        Some(&log_buf),
    )
    .is_err();

    let loop_src = r#"
pub fn manifest() { #{ id: "loop", name: "Loop", category: "Utilities", description: "Loop", sizes: ["small"] } }
pub fn render(ctx) { loop {} }
"#;
    let fuel_trap_ok =
        compile_widget_source("loop", "loop", loop_src, true, Some(&log_buf))
            .ok()
            .is_some_and(|c| {
                eval_widget_sandboxed(SandboxEvalRequest {
                    compiled: &c,
                    instance_id: 2,
                    generation: 1,
                    size: WidgetSize::Small,
                    dev_mode: true,
                    stress_once: None,
                    telemetry: Arc::clone(&tel),
                    settings: Arc::new(BTreeMap::new()),
                    kv_store: Arc::clone(&kv),
                    net_service: Arc::clone(&net),
                    logs: log_buf.clone(),
                    action_slot: None,
                })
                .trap
                .is_some_and(|t| t.kind == TrapKind::BudgetExceeded)
            });

    let bad_ir_src = r#"
pub fn manifest() { #{ id: "bad_ir", name: "Bad IR", category: "Utilities", description: "Bad", sizes: ["small"] } }
pub fn render(ctx) { 42 }
"#;
    let invalid_ir_ok =
        compile_widget_source("bad_ir", "bad_ir", bad_ir_src, true, Some(&log_buf))
            .ok()
            .is_some_and(|c| {
                eval_widget_sandboxed(SandboxEvalRequest {
                    compiled: &c,
                    instance_id: 3,
                    generation: 1,
                    size: WidgetSize::Small,
                    dev_mode: true,
                    stress_once: None,
                    telemetry: tel,
                    settings: Arc::new(BTreeMap::new()),
                    kv_store: kv,
                    net_service: net,
                    logs: log_buf,
                    action_slot: None,
                })
                .trap
                .is_some_and(|t| t.kind == TrapKind::InvalidIr)
            });

    let existing = [CardRectDip {
        x: 24.0,
        y: 44.0,
        w: 164.0,
        h: 164.0,
    }];
    let (nx, ny) = resolve_non_overlapping_position(
        24.0,
        44.0,
        WidgetSize::Small,
        &existing,
        [0.0, 0.0, 1280.0, 800.0],
    );
    let gap_ok = (nx - 24.0).abs() >= 164.0 + WIDGET_COLLISION_GAP_DIP - 0.5
        || (ny - 44.0).abs() >= 164.0 + WIDGET_COLLISION_GAP_DIP - 0.5;

    let same_merge_ok = find_merge_target_card(
        1,
        CardRectDip {
            x: 28.0,
            y: 48.0,
            w: 164.0,
            h: 164.0,
        },
        WidgetSize::Small,
        &[(
            2,
            WidgetSize::Small,
            CardRectDip {
                x: 24.0,
                y: 44.0,
                w: 164.0,
                h: 164.0,
            },
        )],
    ) == Some(2);

    let diff_merge_reject_ok = find_merge_target_card(
        1,
        CardRectDip {
            x: 24.0,
            y: 44.0,
            w: 344.0,
            h: 164.0,
        },
        WidgetSize::Medium,
        &[(
            2,
            WidgetSize::Small,
            CardRectDip {
                x: 24.0,
                y: 44.0,
                w: 164.0,
                h: 164.0,
            },
        )],
    )
    .is_none();

    let all_ok = syntax_ok
        && fuel_trap_ok
        && invalid_ir_ok
        && gap_ok
        && same_merge_ok
        && diff_merge_reject_ok;

    if json {
        let out = serde_json::json!({
            "syntax_diagnostic_ok": syntax_ok,
            "fuel_trap_ok": fuel_trap_ok,
            "invalid_ir_guard_ok": invalid_ir_ok,
            "collision_gap_ok": gap_ok,
            "same_size_merge_ok": same_merge_ok,
            "diff_size_merge_rejected_ok": diff_merge_reject_ok,
            "passed": all_ok,
        });
        if let Ok(text) = serde_json::to_string_pretty(&out) {
            println!("{text}");
        }
    } else {
        println!(
            "sim passed={all_ok} (syntax={syntax_ok}, fuel={fuel_trap_ok}, invalid_ir={invalid_ir_ok}, gap={gap_ok}, merge={same_merge_ok}, diff_reject={diff_merge_reject_ok})"
        );
    }

    if all_ok { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::ElementInfo;
    use shell_widgets::BatteryDeviceTelemetry;

    fn sample_devices(count: usize) -> Vec<BatteryDeviceTelemetry> {
        let all = [
            BatteryDeviceTelemetry {
                name: "工作站笔记本".to_string(),
                kind: "laptop".to_string(),
                percent: 88,
                charging: true,
            },
            BatteryDeviceTelemetry {
                name: "MX Master 4".to_string(),
                kind: "mouse".to_string(),
                percent: 100,
                charging: false,
            },
            BatteryDeviceTelemetry {
                name: "Keychron K10 Max".to_string(),
                kind: "keyboard".to_string(),
                percent: 68,
                charging: false,
            },
            BatteryDeviceTelemetry {
                name: "AirPods Pro".to_string(),
                kind: "airpods".to_string(),
                percent: 72,
                charging: false,
            },
        ];
        all.into_iter().take(count).collect()
    }

    fn eval_and_capture(
        count: usize,
        size: WidgetSize,
        mode: WidgetRenderMode,
        dark: bool,
        rt_trans: bool,
    ) -> (WidgetAuditReport, Vec<ElementInfo>) {
        let src = find_builtin_source("batteries_devices").expect("builtin batteries_devices");
        let logs = HostLogBuffer::new(false);
        let compiled = compile_widget_source("batteries_devices", "batteries_devices", src, true, Some(&logs)).unwrap();
        let mut tel = sample_scene_telemetry_for_locale(UiLocale::ZhCn);
        tel.batteries = sample_devices(count);
        tel.dark_mode = dark;
        tel.reduce_transparency = rt_trans;
        let res = eval_widget_sandboxed(SandboxEvalRequest {
            compiled: &compiled,
            instance_id: 1,
            generation: 1,
            size,
            dev_mode: true,
            stress_once: None,
            telemetry: Arc::new(tel),
            settings: Arc::new(BTreeMap::new()),
            kv_store: Arc::new(WidgetKvStore::in_memory()),
            net_service: Arc::new(SwrNetService::new_headless()),
            logs,
            action_slot: None,
        });
        assert!(res.trap.is_none(), "count={count} size={size:?} trapped: {:?}", res.trap);
        let tree = res.tree.expect("tree");
        let spec = AuditEvalSpec {
            script_arg: "batteries_devices",
            size,
            mode,
            dark,
            reduce_transparency: rt_trans,
            locale: UiLocale::ZhCn,
            png_out: None,
        };
        let (cw, ch) = size.dimensions_dip();
        let pad = 16.0;
        let mut st = DesktopWidgetsState::new([0.0, 0.0, cw + pad * 2.0, ch + pad * 2.0], dark, rt_trans);
        st.locale = UiLocale::ZhCn;
        st.cards.push(DesktopWidgetCardView {
            card_id: 1,
            x_dip: pad,
            y_dip: pad,
            size,
            mode_override: Some(mode),
            smart_rotate_enabled: false,
            active_index: 0,
            entries: vec![DesktopWidgetItemView {
                instance_id: 1,
                widget_id: "batteries_devices".to_string(),
                display_name: "电池与外设".to_string(),
                enabled: true,
                tree: Some(tree.clone()),
                health: WidgetHealthState::Ok { render_us: res.render_us },
                ui_issues: Vec::new(),
            }],
        });
        let mut rt = Runtime::new(st, desktop_widgets_view, (cw + pad * 2.0, ch + pad * 2.0), Env::new(dark, 2.0));
        rt.frame(0.0);
        let els = rt.elements();
        let report = render_and_audit_widget_tree(&spec, &compiled, res.render_us, tree, None);
        (report, els)
    }

    fn el_rect(els: &[ElementInfo], key: &str) -> [f32; 4] {
        els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing `{key}`")).rect
    }

    #[test]
    fn batteries_widget_passes_audit_across_device_counts_sizes_and_themes() {
        for count in 0..=4 {
            for size in [WidgetSize::Small, WidgetSize::Medium, WidgetSize::Large] {
                for (dark, rt_trans) in [(true, false), (false, false), (true, true)] {
                    let (rep, _) = eval_and_capture(count, size, WidgetRenderMode::FullColor, dark, rt_trans);
                    assert!(rep.ui_issues.is_empty(), "count={count} size={size:?} dark={dark} rt={rt_trans}: {:?}", rep.ui_issues);
                }
            }
        }
    }

    #[test]
    fn batteries_small_3_and_4_devices_align_2x2_columns_within_safe_margin() {
        let card_bottom = 16.0 + WidgetSize::Small.dimensions_dip().1;
        let (_, els3) = eval_and_capture(3, WidgetSize::Small, WidgetRenderMode::FullColor, true, false);
        let r0 = el_rect(&els3, "w1-ring_0");
        let r2 = el_rect(&els3, "w1-ring_2");
        let pct2 = el_rect(&els3, "w1-pct_2");
        assert!(((r0[0] + r0[2] * 0.5) - (r2[0] + r2[2] * 0.5)).abs() < 0.5);
        assert!(pct2[1] + pct2[3] <= card_bottom - 12.5);

        let (_, els4) = eval_and_capture(4, WidgetSize::Small, WidgetRenderMode::FullColor, true, false);
        let a0 = el_rect(&els4, "w1-ring_0");
        let a1 = el_rect(&els4, "w1-ring_1");
        let a2 = el_rect(&els4, "w1-ring_2");
        let a3 = el_rect(&els4, "w1-ring_3");
        let pct3 = el_rect(&els4, "w1-pct_3");
        assert!(((a0[0] + a0[2] * 0.5) - (a2[0] + a2[2] * 0.5)).abs() < 0.5);
        assert!(((a1[0] + a1[2] * 0.5) - (a3[0] + a3[2] * 0.5)).abs() < 0.5);
        assert!(pct3[1] + pct3[3] <= card_bottom - 12.5);
    }
}

use std::collections::BTreeMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shell_widget_ir::{CallbackToken, TrapKind, WidgetSize, contains_forbidden_emoji};
use shell_widgets::host::net::validate_fetch_url;
use shell_widgets::{
    HostLogBuffer, HostTelemetrySnapshot, SandboxEvalRequest, SwrNetService, WidgetCommand,
    WidgetKvStore, WidgetMountSpec, WidgetRuntimeHandle, builtin_widgets, compile_widget_source,
    eval_widget_sandboxed, is_ssrf_blocked_ip, sanitize_clipboard_summary,
};

#[test]
fn all_11_builtins_compile_and_render_across_declared_sizes_without_emoji() {
    let tel = Arc::new(HostTelemetrySnapshot::default());
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    net.seed_cache_entry(
        "https://api.open-meteo.com/v1/forecast?latitude=31.23&longitude=121.47&current_weather=true",
        r#"{"current_weather":{"temperature":22.0}}"#,
        10,
    );

    assert_eq!(builtin_widgets().len(), 11);
    for spec in builtin_widgets() {
        let logs = HostLogBuffer::new(true);
        let compiled = compile_widget_source(spec.filename, spec.id, spec.source, true, Some(&logs))
            .unwrap_or_else(|errs| panic!("builtin `{}` failed to compile: {errs:?}", spec.id));
        assert!(compiled.debug_info_enabled);

        for &size in &compiled.manifest.supported_sizes {
            let res = eval_widget_sandboxed(SandboxEvalRequest {
                compiled: &compiled,
                instance_id: 1,
                generation: 1,
                size,
                dev_mode: true,
                stress_once: None,
                telemetry: Arc::clone(&tel),
                settings: Arc::new(BTreeMap::new()),
                kv_store: Arc::clone(&kv),
                net_service: Arc::clone(&net),
                logs: logs.clone(),
                action_slot: None,
            });
            assert!(
                res.trap.is_none(),
                "builtin `{}` trapped for size `{size:?}`: {:?}",
                spec.id,
                res.trap
            );
            let tree = res.tree.expect("valid widget tree");
            assert_eq!(tree.size, size);
            let serialized = serde_json::to_string(&tree).unwrap();
            assert!(
                !contains_forbidden_emoji(&serialized),
                "builtin `{}` emitted forbidden emoji for `{size:?}`",
                spec.id
            );
        }
    }
}

#[test]
fn sandbox_enforces_budget_alloc_permission_and_forbidden_ir_nodes() {
    let tel = Arc::new(HostTelemetrySnapshot::default());
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let logs = HostLogBuffer::new(true);

    // 1. Infinite loop -> BudgetExceeded
    let inf_src = r#"
        pub fn manifest() { #{ id: "inf", name: "Inf", sizes: ["small"], permissions: [] } }
        pub fn render(ctx) { loop { let x = 1 + 1; } }
    "#;
    let inf = compile_widget_source("inf.rn", "inf", inf_src, true, Some(&logs)).unwrap();
    let res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &inf,
        instance_id: 1,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::clone(&tel),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv),
        net_service: Arc::clone(&net),
        logs: logs.clone(),
        action_slot: None,
    });
    assert_eq!(res.trap.unwrap().kind, TrapKind::BudgetExceeded);

    // 2. Memory bomb -> trapped cleanly before unbounded RAM growth
    let mem_src = r#"
        pub fn manifest() { #{ id: "mem", name: "Mem", sizes: ["small"], permissions: [] } }
        pub fn render(ctx) {
            let s = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
            for _ in 0..20 {
                s = `${s}${s}`;
            }
            ui::tree(ui::glass_bg(), 60, 0.5, ui::text("t", "ok", "body", 12.0, "primary"))
        }
    "#;
    let mem = compile_widget_source("mem.rn", "mem", mem_src, true, Some(&logs)).unwrap();
    let mem_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &mem,
        instance_id: 2,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::clone(&tel),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv),
        net_service: Arc::clone(&net),
        logs: logs.clone(),
        action_slot: None,
    });
    let mem_trap = mem_res.trap.expect("memory bomb must trap cleanly");
    assert!(matches!(
        mem_trap.kind,
        TrapKind::AllocLimitExceeded | TrapKind::BudgetExceeded
    ));

    // 3. Undeclared permission -> PermissionDenied
    let perm_src = r#"
        pub fn manifest() { #{ id: "perm", name: "Perm", sizes: ["small"], permissions: [] } }
        pub fn render(ctx) {
            let m = ::host::sys::metrics();
            ui::tree(ui::glass_bg(), 60, 0.5, ui::text("t", `${m.cpu}`, "body", 12.0, "primary"))
        }
    "#;
    let perm = compile_widget_source("perm.rn", "perm", perm_src, true, Some(&logs)).unwrap();
    let perm_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &perm,
        instance_id: 3,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::clone(&tel),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv),
        net_service: Arc::clone(&net),
        logs: logs.clone(),
        action_slot: None,
    });
    assert_eq!(perm_res.trap.unwrap().kind, TrapKind::PermissionDenied);

    // 4. ScrollView / TextInput rejection -> InvalidIr
    let scroll_src = r#"
        pub fn manifest() { #{ id: "bad", name: "Bad", sizes: ["small"], permissions: [] } }
        pub fn render(ctx) {
            #{ background: ui::glass_bg(), next_refresh_secs: 60, relevance: 0.5, root: #{ kind: "scrollview", key: "s" } }
        }
    "#;
    let bad = compile_widget_source("bad.rn", "bad", scroll_src, true, Some(&logs)).unwrap();
    let bad_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &bad,
        instance_id: 4,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: tel,
        settings: Arc::new(BTreeMap::new()),
        kv_store: kv,
        net_service: net,
        logs,
        action_slot: None,
    });
    assert_eq!(bad_res.trap.unwrap().kind, TrapKind::InvalidIr);
}

#[test]
fn clipboard_privacy_redaction_and_net_interlock() {
    let raw = "Authorization eyJhbGciOiJIUzI1NiJ9.abcdefg123456.signature key sk-live-secret12345 card 4111-1111-1111-1234 normal_text ".repeat(2);
    let cleaned = sanitize_clipboard_summary(&raw);
    assert!(cleaned.chars().count() <= 120);
    assert!(!cleaned.contains("eyJhbGci"));
    assert!(!cleaned.contains("sk-live-"));
    assert!(!cleaned.contains("4111-1111"));
    assert!(cleaned.contains("[REDACTED]"));

    let both_src = r#"
        pub fn manifest() {
            #{
                id: "leak",
                name: "Leak",
                sizes: ["small"],
                permissions: ["clipboard.summary", "net.http"],
                allow_domains: ["api.example.com"]
            }
        }
        pub fn render(ctx) {
            let c = ::host::clipboard::summary();
            ui::tree(ui::glass_bg(), 60, 0.5, ui::text("p", `${c.redacted_by_net_policy}:${c.preview}`, "body", 12.0, "primary"))
        }
    "#;
    let logs = HostLogBuffer::new(true);
    let compiled = compile_widget_source("leak.rn", "leak", both_src, true, Some(&logs)).unwrap();
    let res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled,
        instance_id: 9,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::new(WidgetKvStore::in_memory()),
        net_service: Arc::new(SwrNetService::new_headless()),
        logs: logs.clone(),
        action_slot: None,
    });
    let tree = res.tree.unwrap();
    let txt = format!("{:?}", tree.root);
    assert!(txt.contains("\"true:\""));
}

#[test]
fn ssrf_ip_domain_and_swr_nonblocking_checks() {
    for blocked in [
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
        IpAddr::V4(Ipv4Addr::new(172, 16, 1, 1)),
        IpAddr::V4(Ipv4Addr::new(192, 168, 0, 10)),
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        "fc00::1".parse().unwrap(),
        "fe80::1".parse().unwrap(),
        "::ffff:127.0.0.1".parse().unwrap(),
        "::ffff:192.168.1.50".parse().unwrap(),
    ] {
        assert!(is_ssrf_blocked_ip(blocked), "expected blocked IP {blocked}");
    }
    assert!(!is_ssrf_blocked_ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
    assert!(!is_ssrf_blocked_ip(IpAddr::V4(Ipv4Addr::new(198, 18, 1, 39))));
    assert!(!is_ssrf_blocked_ip("2606:4700:4700::1111".parse().unwrap()));

    let domains = vec!["api.open-meteo.com".to_string()];
    assert!(validate_fetch_url("https://api.open-meteo.com/v1/forecast", &domains).is_ok());
    assert!(validate_fetch_url("http://api.open-meteo.com/v1/forecast", &domains).is_err());
    assert!(validate_fetch_url("https://evil.example/steal", &domains).is_err());
    assert!(validate_fetch_url("https://127.0.0.1/admin", &domains).is_err());

    let swr = SwrNetService::new_headless();
    let t0 = Instant::now();
    let (s0, _, _) = swr.get_json_cached("https://api.open-meteo.com/v1/test", 60, &domains);
    assert!(t0.elapsed() < Duration::from_millis(5));
    assert_eq!(s0, "loading");

    swr.seed_cache_entry("https://api.open-meteo.com/v1/test", r#"{"ok":true}"#, 10);
    let (s1, body1, _) = swr.get_json_cached("https://api.open-meteo.com/v1/test", 60, &domains);
    assert_eq!(s1, "fresh");
    assert_eq!(body1.as_deref(), Some(r#"{"ok":true}"#));

    swr.seed_cache_entry("https://api.open-meteo.com/v1/test", r#"{"ok":true}"#, 120);
    let (s2, body2, _) = swr.get_json_cached("https://api.open-meteo.com/v1/test", 60, &domains);
    assert_eq!(s2, "stale");
    assert_eq!(body2.as_deref(), Some(r#"{"ok":true}"#));
}

#[test]
fn kv_quota_and_hot_reload_drop_stale_callback_tokens() {
    let dir = std::env::temp_dir().join("shell_widgets_kv_test");
    let _ = fs::remove_dir_all(&dir);
    let scripts_dir = dir.join("scripts");
    let kv_dir = dir.join("kv");
    fs::create_dir_all(&scripts_dir).unwrap();

    let kv = WidgetKvStore::with_dir(&kv_dir);
    assert!(kv.set_value("w", "big", &"x".repeat(20_000)).is_err());
    for i in 0..20 {
        let _ = kv.set_value("w", &format!("k{i}"), &"a".repeat(8192));
    }
    assert!(kv.bytes_used("w") <= 128 * 1024);
    kv.clear_widget("w");
    assert_eq!(kv.bytes_used("w"), 0);

    let script_path = scripts_dir.join("counter.rn");
    fs::write(
        &script_path,
        r#"
            pub fn manifest() { #{ id: "counter", name: "Counter", sizes: ["small"], permissions: ["storage.kv"] } }
            pub fn on_action(_ctx, slot) { ::host::storage::set_str("clicked", slot); }
            pub fn render(_ctx) {
                let v = ::host::storage::get_str("clicked").unwrap_or("init");
                ui::tree(ui::glass_bg(), 300, 0.5, ui::text("t", v, "body", 12.0, "primary"))
            }
        "#,
    ).unwrap();

    let updates = Arc::new(Mutex::new(Vec::new()));
    let updates_cb = Arc::clone(&updates);
    let handle = WidgetRuntimeHandle::start(
        scripts_dir.clone(),
        kv_dir.clone(),
        true,
        Arc::new(move |batch| {
            updates_cb.lock().unwrap().extend(batch);
        }),
    );

    handle.send(WidgetCommand::Mount(WidgetMountSpec {
        instance_id: 77,
        widget_id: "counter".to_string(),
        script_path: script_path.clone(),
        size: WidgetSize::Small,
        settings: BTreeMap::new(),
    }));
    std::thread::sleep(Duration::from_millis(200));

    // Reload increases generation from 1 -> 2, so stale gen 1 token must be ignored.
    handle.send(WidgetCommand::ForceReloadInstance(77));
    std::thread::sleep(Duration::from_millis(120));
    handle.send(WidgetCommand::InvokeCallback(CallbackToken::new(77, 1, "stale_click")));
    std::thread::sleep(Duration::from_millis(120));

    let list = updates.lock().unwrap();
    assert!(list.iter().all(|u| {
        let s = format!("{:?}", u.tree);
        !s.contains("stale_click")
    }));
    drop(list);

    handle.send(WidgetCommand::InvokeCallback(CallbackToken::new(77, 2, "fresh_click")));
    std::thread::sleep(Duration::from_millis(120));
    let list2 = updates.lock().unwrap();
    assert!(list2.iter().any(|u| format!("{:?}", u.tree).contains("fresh_click")));

    drop(list2);
    handle.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn batteries_and_core_builtins_survive_empty_or_single_device_telemetry() {
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let logs = HostLogBuffer::new(false);

    let mut single_tel = HostTelemetrySnapshot::default();
    single_tel.batteries.truncate(1);
    let mut empty_tel = HostTelemetrySnapshot::default();
    empty_tel.batteries.clear();

    for wid in ["batteries_devices", "clock_calendar", "weather_air", "system_pulse"] {
        let src = shell_widgets::find_builtin_source(wid).unwrap();
        let compiled = compile_widget_source(wid, wid, src, false, Some(&logs)).unwrap();
        for (label, tel) in [("single", &single_tel), ("empty", &empty_tel)] {
            let tel_arc = Arc::new(tel.clone());
            for size in [
                WidgetSize::Small,
                WidgetSize::Medium,
                WidgetSize::Large,
                WidgetSize::AccCircular,
                WidgetSize::AccCorner,
                WidgetSize::AccInline,
                WidgetSize::AccRect,
            ] {
                let res = eval_widget_sandboxed(SandboxEvalRequest {
                    compiled: &compiled,
                    instance_id: 404,
                    generation: 1,
                    size,
                    dev_mode: false,
                    stress_once: None,
                    telemetry: Arc::clone(&tel_arc),
                    settings: Arc::new(BTreeMap::new()),
                    kv_store: Arc::clone(&kv),
                    net_service: Arc::clone(&net),
                    logs: logs.clone(),
                    action_slot: None,
                });
                assert!(
                    res.trap.is_none(),
                    "{wid} ({label}, {size:?}) trapped: {:?}",
                    res.trap
                );
                assert!(
                    res.tree.is_some(),
                    "{wid} ({label}, {size:?}) returned no WidgetTree"
                );
            }
        }
    }
}

#[test]
fn per_instance_config_and_calendar_temp_bar_ir_decode_cleanly() {
    let src = r#"
        pub fn manifest() {
            #{ id: "cfg_test", name: "Cfg", sizes: ["medium"], permissions: ["time", "net.http"], allow_domains: ["api.open-meteo.com", "ipwho.is"] }
        }
        pub fn render(_ctx) {
            let unit = ::host::config::get("unit", "c");
            let loc = ::host::weather::auto_location();
            let w = ::host::weather::forecast(loc.lat, loc.lon);
            let root = ui::col("r", 4.0, 14.0, "start", [
                ui::text("u", `${unit}:${w.cond_label}`, "body", 12.0, "primary"),
                ui::calendar_grid("cal", 2024, 2, 29, false),
                ui::temp_bar("tb", 0.25, 0.78, 0.55)
            ]);
            ui::tree(ui::gradient(w.sky_from, w.sky_to, 150.0), 60, 0.8, root)
        }
    "#;
    let logs = HostLogBuffer::new(true);
    let compiled = compile_widget_source("cfg_test.rn", "cfg_test", src, true, Some(&logs)).unwrap();
    let mut cfg = BTreeMap::new();
    cfg.insert("unit".to_string(), "f".to_string());
    let res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled,
        instance_id: 901,
        generation: 1,
        size: WidgetSize::Medium,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()),
        settings: Arc::new(cfg),
        kv_store: Arc::new(WidgetKvStore::in_memory()),
        net_service: Arc::new(SwrNetService::new_headless()),
        logs,
        action_slot: None,
    });
    assert!(res.trap.is_none(), "unexpected trap: {:?}", res.trap);
    let tree = res.tree.unwrap();
    let dumped = format!("{:?}", tree.root);
    assert!(dumped.contains("f:"));
    assert!(dumped.contains("days_in_month: 29"));
    assert!(dumped.contains("first_weekday_sun0: 4"));
}

fn telemetry_for_test_locale(locale_tag: &str) -> HostTelemetrySnapshot {
    let wloc = shell_widgets::WidgetLocale::from_tag(locale_tag);
    HostTelemetrySnapshot {
        locale: locale_tag.to_string(),
        date_label: shell_widgets::format_date_label(wloc, 12, 10),
        weekday_label: shell_widgets::format_weekday_label(wloc, 4).to_string(),
        location_name: shell_widgets::localize_city_name("上海", wloc),
        ..HostTelemetrySnapshot::default()
    }
}

#[test]
fn all_11_builtins_render_localized_en_us_and_zh_tw_and_worker_refreshes_on_locale_change() {
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let logs = HostLogBuffer::new(false);

    for tag in ["en-US", "zh-TW"] {
        let tel = Arc::new(telemetry_for_test_locale(tag));
        for spec in builtin_widgets() {
            let compiled =
                compile_widget_source(spec.filename, spec.id, spec.source, false, Some(&logs))
                    .unwrap_or_else(|e| panic!("compile {} ({tag}): {e:?}", spec.id));
            for &sz in &compiled.manifest.supported_sizes {
                let res = eval_widget_sandboxed(SandboxEvalRequest {
                    compiled: &compiled,
                    instance_id: 700,
                    generation: 1,
                    size: sz,
                    dev_mode: false,
                    stress_once: None,
                    telemetry: Arc::clone(&tel),
                    settings: Arc::new(BTreeMap::new()),
                    kv_store: Arc::clone(&kv),
                    net_service: Arc::clone(&net),
                    logs: logs.clone(),
                    action_slot: None,
                });
                assert!(res.trap.is_none(), "{} {sz:?} ({tag}) trapped", spec.id);
                let tree = res.tree.expect("widget tree");
                if tag == "en-US" && sz == WidgetSize::Small {
                    let dump = format!("{:?}", tree.root);
                    for forbidden in ["待办", "备忘录", "系统资源", "多云转晴", "点击切换"] {
                        assert!(!dump.contains(forbidden), "{} en-US leaked `{forbidden}`", spec.id);
                    }
                    if spec.id == "notes_quick" {
                        assert!(dump.contains("Quick Notes"), "notes_quick dump: {dump}");
                    }
                }
            }
        }
    }

    let tmp = std::env::temp_dir().join(format!("widget_i18n_worker_{}", std::process::id()));
    let scripts_dir = tmp.join("scripts");
    let kv_dir = tmp.join("kv");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&scripts_dir).unwrap();
    let script_path = scripts_dir.join("notes_quick.rn");
    let notes_src = shell_widgets::find_builtin_source("notes_quick").unwrap();
    fs::write(&script_path, notes_src).unwrap();

    let updates = Arc::new(Mutex::new(Vec::new()));
    let updates_cb = Arc::clone(&updates);
    let handle = WidgetRuntimeHandle::start(
        scripts_dir,
        kv_dir,
        false,
        Arc::new(move |batch| updates_cb.lock().unwrap().extend(batch)),
    );
    handle.send(WidgetCommand::UpdateTelemetry(Arc::new(telemetry_for_test_locale("zh-CN"))));
    handle.send(WidgetCommand::Mount(WidgetMountSpec {
        instance_id: 88,
        widget_id: "notes_quick".to_string(),
        script_path,
        size: WidgetSize::Small,
        settings: BTreeMap::new(),
    }));
    std::thread::sleep(Duration::from_millis(220));
    handle.send(WidgetCommand::UpdateTelemetry(Arc::new(telemetry_for_test_locale("en-US"))));
    std::thread::sleep(Duration::from_millis(220));

    let list = updates.lock().unwrap();
    let saw_cn = list.iter().any(|u| format!("{:?}", u.tree).contains("快速备忘录"));
    let saw_en = list.iter().any(|u| format!("{:?}", u.tree).contains("Quick Notes"));
    assert!(saw_cn && saw_en, "worker updates count={} cn={saw_cn} en={saw_en}", list.len());
    drop(list);
    handle.shutdown();
    let _ = fs::remove_dir_all(&tmp);
}

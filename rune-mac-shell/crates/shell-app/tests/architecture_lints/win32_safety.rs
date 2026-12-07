use crate::*;

#[test]
fn redline_no_bare_sendmessagew_outside_tests() {
    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        if prod.contains("SendMessageW(") {
            violations.push(path.display().to_string());
        }
    }
    assert!(
        violations.is_empty(),
        "bare SendMessageW( found in production code (use SendMessageTimeoutW or SendNotifyMessageW): {violations:?}"
    );
}

#[test]
fn redline_no_load_system_fonts_anywhere() {
    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);

    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        if prod.contains("load_system_fonts") {
            violations.push(path.display().to_string());
        }
    }
    assert!(
        violations.is_empty(),
        "forbidden full-disk load_system_fonts found: {violations:?}"
    );
}

#[test]
fn redline_dock_never_uses_appbar_or_spi_setworkarea() {
    let crates_dir = workspace_crates_dir();
    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);

    let multi_monitor_files = module_sources("shell-app", "multi_monitor");
    assert!(
        !multi_monitor_files.is_empty(),
        "expected crates/shell-app/src/multi_monitor module to exist for Dock AppBar/WorkArea lint"
    );

    let mut saw_multi_monitor = false;
    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);

        if prod.contains("ABE_BOTTOM") {
            violations.push(format!("ABE_BOTTOM forbidden globally: {}", path.display()));
        }

        let is_multi_monitor = is_in_module(&path, "shell-app", "multi_monitor");
        if is_multi_monitor {
            saw_multi_monitor = true;
        }
        let is_dock_file = is_multi_monitor
            || path.strip_prefix(&crates_dir).ok().is_some_and(|rel| {
                rel.components().skip(2).any(|c| {
                    c.as_os_str()
                        .to_str()
                        .is_some_and(|s| s.to_ascii_lowercase().contains("dock"))
                })
            });
        if is_dock_file {
            for forbidden in ["SHAppBarMessage", "ABE_BOTTOM", "SPI_SETWORKAREA"] {
                if prod.contains(forbidden) {
                    violations.push(format!("{} contains forbidden {forbidden}", path.display()));
                }
            }
        }
    }
    assert!(
        saw_multi_monitor,
        "expected crates/shell-app/src/multi_monitor module to be scanned by Dock AppBar/WorkArea lint"
    );
    assert!(
        violations.is_empty(),
        "Dock work-area / AppBar redline violated: {violations:?}"
    );
}

#[test]
fn redline_no_blocking_winrt_get_in_ui_or_winrt_modules() {
    assert!(
        !module_sources("shell-win32", "controls").is_empty(),
        "expected crates/shell-win32/src/controls module to exist"
    );
    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);

    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        let in_controls = is_in_module(&path, "shell-win32", "controls");
        for (idx, line) in prod.lines().enumerate() {
            if !line.contains(".get()") {
                continue;
            }
            // Note: `rune::Live::get()` in UI transforms has receiver like `slot.icon_lift.get()`,
            // `slot.offset_x.get()`, or `self.enter_opacity.get()`. Reject any `.get()` that looks
            // like WinRT async completion (`Async`, `Request`, `Media`, `TryGet`, `hwnd.get()`, etc.
            // except RawWindowHandle `win32.hwnd.get()`), and forbid all `.get()` inside `controls`.
            let normalized = line.trim();
            let is_known_safe_non_winrt = normalized.contains(".icon_lift.get()")
                || normalized.contains(".offset_x.get()")
                || normalized.contains("enter_opacity.get()")
                || normalized.contains("win32.hwnd.get()")
                || normalized.contains("MENUBAR_COMPOSITOR_SLOT.get()")
                || normalized.contains("LOG_FILE.get()")
                || normalized.contains("NonZero")
                || normalized.contains(".map(|n| n.get() as u32)")
                || normalized.contains("std::env::");
            if !is_known_safe_non_winrt || (in_controls && !normalized.contains(".map(|n| n.get() as u32)")) {
                violations.push(format!("{}:{}: {}", path.display(), idx + 1, normalized));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "potential blocking WinRT .get() call detected: {violations:?}"
    );
}

#[test]
fn redline_native_handles_contained_inside_raii_module() {
    assert!(
        !module_sources("shell-win32", "raii").is_empty(),
        "expected crates/shell-win32/src/raii module to exist"
    );
    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);

    let mut violations = Vec::new();
    for path in files {
        let is_shell_win32_raii = is_in_module(&path, "shell-win32", "raii");
        if is_shell_win32_raii {
            continue;
        }
        let is_tap_dll_raii = is_in_module(&path, "tray-tap-dll", "raii");
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        for symbol in ["GetIconInfo", "OpenProcess", "VirtualAllocEx"] {
            if is_tap_dll_raii && matches!(symbol, "GetIconInfo" | "OpenProcess") {
                continue;
            }
            if prod.contains(symbol) {
                violations.push(format!("{} uses {symbol} outside raii module", path.display()));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "bare Win32 resource API used outside raii module: {violations:?}"
    );
}

/// Regression guard: emptying the process working set (or trimming the process-shared GPU
/// device) on every popover / Spotlight / tooltip release pages out the live Dock and MenuBar
/// and makes every later frame stall on page faults. Only the one-shot startup trim in
/// `shell-app/src/{main,app}` may call `trim_process_working_set`, and no crate may call
/// `trim_dxgi_device`.
#[test]
fn redline_no_working_set_or_gpu_trim_on_hot_paths() {
    assert!(
        !module_sources("shell-win32", "explorer_guard").is_empty(),
        "expected crates/shell-win32/src/explorer_guard module to exist"
    );
    assert!(
        !shell_app_main_sources().is_empty(),
        "expected crates/shell-app/src/main module to exist"
    );

    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);

    let mut startup_trim_calls = 0usize;
    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        let is_definition = is_in_module(&path, "shell-win32", "explorer_guard")
            || path.ends_with(Path::new("shell-win32").join("src").join("lib.rs"));
        let is_startup_main =
            is_in_module(&path, "shell-app", "main") || is_in_module(&path, "shell-app", "app");
        if !is_definition && !is_startup_main && prod.contains("trim_process_working_set") {
            violations.push(format!("{} calls trim_process_working_set", path.display()));
        }
        if is_startup_main {
            startup_trim_calls += prod.matches("trim_process_working_set()").count();
        }
        if prod.contains("trim_dxgi_device") {
            violations.push(format!("{} calls trim_dxgi_device", path.display()));
        }
    }
    if startup_trim_calls > 1 {
        violations.push(format!(
            "shell-app main/app startup trims the working set {startup_trim_calls} times (max 1)"
        ));
    }

    let host_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/rune/crates/rune/src/window/host");
    if host_dir.is_dir() {
        let mut host_files = Vec::new();
        collect_prod_rs_files(&host_dir, &mut host_files);
        for host in host_files {
            let host_src = strip_comments_and_inline_tests(
                &fs::read_to_string(&host).expect("read vendor rune host source"),
            );
            if host_src.contains("trim_dxgi_device") {
                violations.push(format!("rune host ({}) trims the shared DXGI device", host.display()));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "working-set / GPU trim on a hot path (causes UI stutter): {violations:?}"
    );
}

/// Regression guard: MenuBar/Dock persistent overlays in `shell-app/src/{main,app}` must size &
/// position in exact device pixels via `SetWindowPos` (`position_window_px`), never via Rune's DIP
/// `resize_instant` (which queues later on the event loop and multiplies by winit's cached scale
/// factor, overwriting exact pixel bounds).
#[test]
fn redline_shell_overlays_never_resized_via_rune_dip_frames() {
    let main_files = shell_app_main_sources();
    assert!(
        !main_files.is_empty(),
        "expected crates/shell-app/src/main module to exist"
    );
    let mut violations = Vec::new();
    for path in main_files {
        let content = fs::read_to_string(&path).expect("read shell-app main/app source");
        let prod = strip_comments_and_inline_tests(&content);
        if prod.contains("resize_instant(") {
            violations.push(format!(
                "persistent overlay relayout in {} must not call resize_instant(",
                path.display()
            ));
        }
    }
    assert!(
        violations.is_empty(),
        "persistent overlay relayout used Rune DIP resize_instant(: {violations:?}"
    );
}

/// Regression guard (Round 2):
/// 1. `fn main()` in `shell-app/src/main.rs` MUST enable `PER_MONITOR_AWARE_V2` on its first line
///    before any Win32 / winit / Rune initialization.
/// 2. `shell-app/src/{main,app}` MUST NOT register secondary/primary `MenuBarAppBar` or broadcast
///    `HWND_BROADCAST` `SPI_SETWORKAREA` (pure kernel `SPI_SETWORKAREA` + targeted single-HWND
///    clearance only).
/// 3. No production file in `crates/` may combine `HWND_BROADCAST` with `SPI_SETWORKAREA` inside
///    a broadcast call, and `shell-win32/src/appbar` module must contain zero `HWND_BROADCAST`.
#[test]
fn redline_pmv2_first_line_and_no_hwnd_broadcast_workarea() {
    let crates_dir = workspace_crates_dir();
    let main_path = crates_dir.join("shell-app").join("src").join("main.rs");
    let main_prod = strip_comments_and_inline_tests(&fs::read_to_string(&main_path).expect("read main.rs"));

    let main_idx = main_prod
        .find("fn main()")
        .expect("fn main() must exist in shell-app/src/main.rs");
    let body_after_brace = main_prod[main_idx..]
        .find('{')
        .map(|off| main_prod[main_idx + off + 1..].trim_start())
        .expect("fn main() body");
    assert!(
        body_after_brace.starts_with("let dpi_v2_ok = shell_win32::dpi::enable_process_per_monitor_dpi_v2();"),
        "first statement of fn main() MUST call enable_process_per_monitor_dpi_v2(); got: {:?}",
        &body_after_brace[..body_after_brace.len().min(120)]
    );

    let main_files = shell_app_main_sources();
    assert!(
        !main_files.is_empty(),
        "expected crates/shell-app/src/main module to exist"
    );
    for path in main_files {
        let prod = strip_comments_and_inline_tests(&fs::read_to_string(&path).expect("read main/app source"));
        assert!(
            !prod.contains("MenuBarAppBar::register"),
            "{} must use pure kernel SPI_SETWORKAREA, not MenuBarAppBar::register",
            path.display()
        );
        assert!(
            !prod.contains("HWND_BROADCAST"),
            "{} must never use HWND_BROADCAST",
            path.display()
        );
    }

    let appbar_files = module_sources("shell-win32", "appbar");
    assert!(
        !appbar_files.is_empty(),
        "expected crates/shell-win32/src/appbar module to exist"
    );
    for path in appbar_files {
        let appbar_prod =
            strip_comments_and_inline_tests(&fs::read_to_string(&path).expect("read appbar source"));
        assert!(
            !appbar_prod.contains("HWND_BROADCAST"),
            "{} must never broadcast HWND_BROADCAST",
            path.display()
        );
    }

    assert!(
        !shell_win32::explorer_guard::is_spi_action_allowed_for_hwnd_broadcast(
            windows::Win32::UI::WindowsAndMessaging::SPI_SETWORKAREA.0
        ),
        "SPI_SETWORKAREA must be explicitly forbidden from HWND_BROADCAST"
    );
}

#[test]
fn redline_zero_external_window_pushdown_zero_workarea_watchdog_and_winevent_line1_filter() {
    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);

    let forbidden_symbols = [
        "enforce_menubar_clearance",
        "check_and_repair_workareas_and_clearance",
        "WORKAREA_WATCHDOG_INTERVAL_MS",
        "maybe_clamp_zoomed_window",
        "clamp_zoomed_window_below_menubar",
    ];
    let mut violations = Vec::new();
    let mut seen_win_event_procs = 0usize;

    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        for sym in forbidden_symbols {
            if prod.contains(sym) {
                violations.push(format!("{} contains forbidden symbol `{sym}`", path.display()));
            }
        }

        let mut search_from = 0usize;
        while let Some(rel) = prod[search_from..].find("unsafe extern \"system\" fn ") {
            let fn_start = search_from + rel;
            let after_kw = &prod[fn_start + "unsafe extern \"system\" fn ".len()..];
            let name_end = after_kw.find('(').unwrap_or(0);
            let fn_name = after_kw[..name_end].trim();
            search_from = fn_start + "unsafe extern \"system\" fn ".len() + name_end;

            let lower_name = fn_name.to_ascii_lowercase();
            if !lower_name.contains("win_event_proc") && !lower_name.contains("winevent_proc") {
                continue;
            }
            seen_win_event_procs += 1;
            let Some(sig_open_brace) = prod[search_from..].find('{') else {
                violations.push(format!("{}:{fn_name} missing body brace", path.display()));
                continue;
            };
            let body_trimmed = prod[search_from + sig_open_brace + 1..].trim_start();
            let required_prefix =
                "if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid()";
            if !body_trimmed.starts_with(required_prefix) {
                let preview = &body_trimmed[..body_trimmed.len().min(120)];
                violations.push(format!(
                    "{}:{fn_name} first line must start with `{required_prefix}`, got `{preview}`",
                    path.display()
                ));
            }
        }
    }

    assert!(
        seen_win_event_procs >= 5,
        "expected to audit all 5 WinEventProc hooks across shell-win32, found {seen_win_event_procs}"
    );
    assert!(
        violations.is_empty(),
        "zero-loop / WinEventProc line-1 filter redline violated: {violations:?}"
    );
}

/// Stage 6 Gate 3: Production `.rs` sources must contain zero hand-rolled `#[link(...)]` /
/// `extern "system" {` blocks (unexposed OS entry points must use `windows_link::link!`) and zero
/// raw Registry / OS version Win32 APIs (`RegOpenKeyExW`, `RegQueryValueExW`, `RegSetValueExW`,
/// `GetVersionExW`, `RtlGetVersion`).
#[test]
fn redline_no_hand_rolled_extern_blocks_or_raw_registry_version_apis() {
    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);
    assert!(!files.is_empty());

    let forbidden_tokens = [
        "#[link(",
        "extern \"system\" {",
        "extern \"C\" {",
        "RegOpenKeyExW",
        "RegQueryValueExW",
        "RegSetValueExW",
        "GetVersionExW",
        "RtlGetVersion",
    ];

    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        for (line_idx, line) in prod.lines().enumerate() {
            for token in forbidden_tokens {
                if line.contains(token) {
                    violations.push(format!(
                        "{}:{}: forbidden raw FFI/Registry/Version token `{token}` -> {}",
                        path.display(),
                        line_idx + 1,
                        line.trim()
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "hand-rolled FFI / raw Registry / raw OS version redline violated: {violations:?}"
    );
}

/// Stage 6 Gate 4: Blocking WinRT async `.join()` calls are strictly confined to
/// `crates/shell-app/src/os_services/` MTA thread-pool paths and forbidden in `shell-ui`,
/// `macos-kit`, `macos-kit-studio`, `shell-compositor`, `shell-win32/src/controls` module, and
/// main/UI thread code.
#[test]
fn redline_winrt_async_join_confined_to_os_services_mta() {
    assert!(
        !module_sources("shell-app", "os_services").is_empty(),
        "expected crates/shell-app/src/os_services module to exist"
    );
    assert!(
        !module_sources("shell-win32", "controls").is_empty(),
        "expected crates/shell-win32/src/controls module to exist"
    );

    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);
    assert!(!files.is_empty());

    let mut saw_os_services_mta = false;
    let mut violations = Vec::new();
    for path in files {
        if is_in_module(&path, "shell-app", "os_services") {
            saw_os_services_mta = true;
            continue;
        }
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        for (line_idx, line) in prod.lines().enumerate() {
            if !line.contains(".join()") {
                continue;
            }
            let trimmed = line.trim();
            // Permit only explicit `std::thread::JoinHandle::join()` teardown calls in non-UI
            // service Drop guards; reject all WinRT `IAsyncOperation::join()` outside `os_services`.
            let is_thread_handle_teardown = trimmed.contains("handle.join()")
                || trimmed.contains("prev_handle.join()")
                || trimmed.contains("join_handle.join()")
                || trimmed.contains("join.join()")
                || trimmed.contains("h.join()");
            let in_strict_zero_join_surface = path
                .components()
                .any(|c| matches!(c.as_os_str().to_str(), Some("shell-ui" | "macos-kit" | "macos-kit-studio")))
                || is_in_module(&path, "shell-win32", "controls");
            if in_strict_zero_join_surface || !is_thread_handle_teardown {
                violations.push(format!(
                    "{}:{}: blocking .join() outside os_services MTA pool -> {trimmed}",
                    path.display(),
                    line_idx + 1
                ));
            }
        }
    }

    assert!(
        saw_os_services_mta,
        "expected crates/shell-app/src/os_services/ to be discovered by lint"
    );
    assert!(
        violations.is_empty(),
        "WinRT async .join() isolation redline violated: {violations:?}"
    );
}

fn find_fixed_byte_prefix_slice_ascii_ci(cleaned: &str) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    for (eq_pos, _) in cleaned.match_indices("eq_ignore_ascii_case(") {
        let before_eq = cleaned[..eq_pos].trim_end();
        let Some(before_dot) = before_eq.strip_suffix('.') else {
            continue;
        };
        let before_bracket = before_dot.trim_end();
        let Some(inside_end) = before_bracket.strip_suffix(']') else {
            continue;
        };
        let Some(lbracket) = inside_end.rfind('[') else {
            continue;
        };
        let compact: String = inside_end[lbracket + 1..]
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        let is_fixed_prefix = compact
            .strip_prefix("0..")
            .or_else(|| compact.strip_prefix(".."))
            .is_some_and(|end| !end.is_empty() && end.bytes().all(|b| b.is_ascii_digit()));
        if is_fixed_prefix {
            let line = cleaned[..eq_pos].bytes().filter(|&b| b == b'\n').count() + 1;
            hits.push((line, format!("[{compact}].eq_ignore_ascii_case(")));
        }
    }
    hits
}

/// Gate 29 (Post-Ablation / T1 Regression): forbid fixed-byte prefix indexing immediately
/// followed by `.eq_ignore_ascii_case(` in production Rust code, because slicing arbitrary UTF-8
/// at a fixed byte offset panics on non-ASCII char boundaries (use `.get(..N)` or
/// `starts_with_ignore_ascii_case` helpers instead).
#[test]
fn redline_no_fixed_byte_prefix_slice_ascii_ci() {
    let safe_sample =
        "fn safe(s: &str) -> bool { s.get(..17).is_some_and(|p| p.eq_ignore_ascii_case(\"x\")) }";
    assert!(find_fixed_byte_prefix_slice_ascii_ci(safe_sample).is_empty());

    let unsafe_short = "fn bad1(s: &str) -> bool { s[..17].eq_ignore_ascii_case(\"x\") }";
    assert_eq!(find_fixed_byte_prefix_slice_ascii_ci(unsafe_short).len(), 1);

    let unsafe_multiline =
        "fn bad2(s: &str) -> bool {\n    s[0..6]\n        .eq_ignore_ascii_case(\"prefix\")\n}";
    assert_eq!(
        find_fixed_byte_prefix_slice_ascii_ci(unsafe_multiline),
        vec![(3, "[0..6].eq_ignore_ascii_case(".to_string())]
    );

    let mut violations = Vec::new();
    for file in collect_all_crate_src_files() {
        let src = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", file.display()));
        let cleaned = strip_comments_and_inline_tests(&src);
        let rel = crates_rel(&file);
        for (line, pattern) in find_fixed_byte_prefix_slice_ascii_ci(&cleaned) {
            violations.push(format!("{rel}:{line}: {pattern}"));
        }
    }
    assert!(
        violations.is_empty(),
        "fixed-byte prefix slices before `.eq_ignore_ascii_case(` panic on non-ASCII paths; use `.get(..N)` instead:\n{}",
        violations.join("\n")
    );
}


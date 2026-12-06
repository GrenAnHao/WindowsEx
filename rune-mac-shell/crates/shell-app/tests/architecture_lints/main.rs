//! Layer 1 Automated Gate: Static Architectural & Security Redline Lints.
//!
//! Recursively scans production `.rs` source files across `crates/` (stripping comments and
//! `#[cfg(test)]` modules, skipping `tests/` directories) and enforces:
//! 1. No bare external `SendMessageW(` calls (must use `SendMessageTimeoutW` / `SendNotifyMessageW`).
//! 2. No `load_system_fonts` disk scans.
//! 3. No `SHAppBarMessage`, `ABE_BOTTOM`, or `SPI_SETWORKAREA` in Dock modules (and no `ABE_BOTTOM`
//!    anywhere in the workspace).
//! 4. No blocking WinRT `.get()` calls inside UI, compositor, or WinRT modules, and WinRT `.join()`
//!    strictly confined to `crates/shell-app/src/os_services/` MTA thread-pool paths.
//! 5. `GetIconInfo`, `OpenProcess`, and `VirtualAllocEx` strictly inside `shell-win32/src/raii`
//!    module (`raii.rs` or `raii/**/*.rs`), plus `GetIconInfo` / `OpenProcess` inside
//!    `tray-tap-dll/src/raii` (never `VirtualAllocEx` in `tray-tap-dll`).
//! 6. Every entry in `shell_ui::CONCENTRIC_CORNER_SPECS` obeys `|R_outer - (R_inner + Pad)| <= 1.0`.
//! 7. Pure UI crates (`shell-ui`, `macos-kit`, `macos-kit-studio`) have zero `windows*` dependencies
//!    and enforce `#![forbid(unsafe_code)]`; workspace never depends on competing `windows-*` UI
//!    crates (`windows-window`, `windows-reactor`, `windows-canvas`, `windows-composition`,
//!    `windows-animation`).
//! 8. Zero hand-rolled `#[link(...)]` / `extern "system" {` blocks (unexposed APIs use
//!    `windows_link::link!`) and zero raw `RegOpenKeyExW` / `RegQueryValueExW` / `RegSetValueExW` /
//!    `GetVersionExW` / `RtlGetVersion` calls in production code.
//! 9. WPN Takeover safety: zero writes to `PushNotifications\ToastEnabled` or
//!    `Notifications\Settings\<AUMID>\Enabled` (which drop notifications at platform level);
//!    `sqlite3_open_v2` strictly confined to `crates/shell-app/src/os_services/wpn/wpndb.rs`;
//!    `windows_link::link!` strictly confined to the explicit NTDLL allowlist (including `wnf.rs`).
//! 10. Read-only `tray-readonly-tap` boundaries: `WH_GETMESSAGE` strictly confined to
//!     `crates/tray-tap-dll/src/` and `crates/shell-win32/src/tray/tap_client.rs`; `SetWindowsHookExW`
//!     confined to documented hook allowlist; zero `CreateRemoteThread`; zero new
//!     `WriteProcessMemory` outside frozen `crates/shell-win32/src/tray/core.rs`; minimal
//!     dependencies in `crates/tray-tap-dll/Cargo.toml` (zero `wgpu`/`rune`/`tokio`/workspace UI).

use std::fs;
use std::path::{Path, PathBuf};

use shell_ui::{CONCENTRIC_CORNER_SPECS, CONCENTRICITY_MAX_ERROR_DIP};

mod size_budget;

fn workspace_crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ parent")
        .to_path_buf()
}

fn collect_prod_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "tests" || n == "target") {
                continue;
            }
            collect_prod_rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs")
            && !path.file_name().is_some_and(|n| n == "tests.rs")
        {
            out.push(path);
        }
    }
}

/// Collects all production `.rs` source files for `crates/<crate_name>/src/<module_name>`,
/// matching both single-file (`<module_name>.rs`) and directory (`<module_name>/**/*.rs`) modules.
fn module_sources(crate_name: &str, module_name: &str) -> Vec<PathBuf> {
    let src_dir = workspace_crates_dir().join(crate_name).join("src");
    let mut out = Vec::new();
    let single_file = src_dir.join(format!("{module_name}.rs"));
    if single_file.is_file() {
        out.push(single_file);
    }
    let mod_dir = src_dir.join(module_name);
    if mod_dir.is_dir() {
        collect_prod_rs_files(&mod_dir, &mut out);
    }
    out.sort();
    out
}

/// Returns `true` when `path` belongs to `crates/<crate_name>/src/<module_name>` (either
/// `<module_name>.rs` or any `.rs` file inside `<module_name>/`).
fn is_in_module(path: &Path, crate_name: &str, module_name: &str) -> bool {
    let src_dir = workspace_crates_dir().join(crate_name).join("src");
    path == src_dir.join(format!("{module_name}.rs")) || path.starts_with(src_dir.join(module_name))
}

/// Collects all production `.rs` source files belonging to `shell-app`'s entrypoint and extracted
/// `app` orchestration modules (`src/main.rs`, `src/main/**/*.rs`, `src/app.rs`, `src/app/**/*.rs`).
fn shell_app_main_sources() -> Vec<PathBuf> {
    let mut out = module_sources("shell-app", "main");
    out.extend(module_sources("shell-app", "app"));
    out.sort();
    out
}

/// Strips `//` line comments, `/* ... */` block comments, and any `#[cfg(test)] mod ... { ... }`
/// inline test modules so lints verify production code paths cleanly.
fn strip_comments_and_inline_tests(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut no_comments = Vec::with_capacity(len);
    let mut i = 0usize;
    let mut in_string = false;
    let mut raw_hashes: Option<usize> = None;
    let mut block_depth = 0usize;

    while i < len {
        if block_depth > 0 {
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
                continue;
            }
            if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
                continue;
            }
            if bytes[i] == b'\n' {
                no_comments.push(b'\n');
            }
            i += 1;
            continue;
        }

        if let Some(hashes) = raw_hashes {
            no_comments.push(bytes[i]);
            if bytes[i] == b'"' {
                let mut matched = 0usize;
                while matched < hashes && i + 1 + matched < len && bytes[i + 1 + matched] == b'#'
                {
                    matched += 1;
                }
                if matched == hashes {
                    no_comments.extend(std::iter::repeat_n(b'#', hashes));
                    i += 1 + hashes;
                    raw_hashes = None;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        if in_string {
            no_comments.push(bytes[i]);
            if bytes[i] == b'\\' && i + 1 < len {
                no_comments.push(bytes[i + 1]);
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
            continue;
        }

        // Raw string literals (`r"..."`, `r#"..."#`, `br"..."`, `br#"..."#`) not preceded by ident.
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !prev_is_ident && (bytes[i] == b'r' || (bytes[i] == b'b' && i + 1 < len && bytes[i + 1] == b'r')) {
            let prefix_len = if bytes[i] == b'b' { 2 } else { 1 };
            let mut j = i + prefix_len;
            while j < len && bytes[j] == b'#' {
                j += 1;
            }
            if j < len && bytes[j] == b'"' {
                no_comments.extend_from_slice(&bytes[i..=j]);
                raw_hashes = Some(j - (i + prefix_len));
                i = j + 1;
                continue;
            }
        }

        // Char literals (`'"'`, `'\''`, `'\\'`, `'x'`, `'\u{...}'`) without misparsing lifetimes `'a`.
        if bytes[i] == b'\'' && i + 1 < len {
            if bytes[i + 1] == b'\\' {
                let mut k = i + 3;
                let mut matched = false;
                while k < len && k <= i + 16 && bytes[k] != b'\n' {
                    if bytes[k] == b'\'' {
                        no_comments.extend_from_slice(&bytes[i..=k]);
                        i = k + 1;
                        matched = true;
                        break;
                    }
                    k += 1;
                }
                if matched {
                    continue;
                }
            } else if let Some(ch) = src[i + 1..].chars().next() {
                let end = i + 1 + ch.len_utf8();
                if end < len && bytes[end] == b'\'' {
                    no_comments.extend_from_slice(&bytes[i..=end]);
                    i = end + 1;
                    continue;
                }
            }
        }

        if bytes[i] == b'"' {
            in_string = true;
        }
        no_comments.push(bytes[i]);
        i += 1;
    }

    let no_comments = String::from_utf8_lossy(&no_comments).into_owned();

    // Strip any `#[cfg(test)]` item blocks (`{ ... }`) or semicolon declarations (`mod tests;`,
    // `static ...;`), respecting `[...]` / `(...)` nesting so array types like `[f32; 4]` don't
    // terminate early.
    let mut out = String::with_capacity(no_comments.len());
    let mut rest = no_comments.as_str();
    while let Some(pos) = rest.find("#[cfg(test)]") {
        out.push_str(&rest[..pos]);
        let after_attr = &rest[pos + "#[cfg(test)]".len()..];
        let bytes = after_attr.as_bytes();
        let mut idx = 0usize;
        let mut bracket_depth = 0usize;
        let mut paren_depth = 0usize;
        let mut end_idx = after_attr.len();
        let mut found_delimiter = false;
        while idx < bytes.len() {
            match bytes[idx] {
                b'[' => bracket_depth += 1,
                b']' => bracket_depth = bracket_depth.saturating_sub(1),
                b'(' => paren_depth += 1,
                b')' => paren_depth = paren_depth.saturating_sub(1),
                b';' if bracket_depth == 0 && paren_depth == 0 => {
                    end_idx = idx + 1;
                    found_delimiter = true;
                    break;
                }
                b'{' if bracket_depth == 0 && paren_depth == 0 => {
                    let mut depth = 0usize;
                    for (rel, ch) in after_attr[idx..].char_indices() {
                        match ch {
                            '{' => depth += 1,
                            '}' => {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    end_idx = idx + rel + 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    found_delimiter = true;
                    break;
                }
                _ => {}
            }
            idx += 1;
        }
        if !found_delimiter {
            rest = after_attr;
            break;
        }
        rest = &after_attr[end_idx..];
    }
    out.push_str(rest);
    out
}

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

#[test]
fn redline_concentric_corner_tokens_satisfy_equation() {
    assert!(!CONCENTRIC_CORNER_SPECS.is_empty());
    for spec in CONCENTRIC_CORNER_SPECS {
        let err = spec.error_dip();
        assert!(
            err <= CONCENTRICITY_MAX_ERROR_DIP,
            "{}: |{} - ({} + {})| = {err} > {CONCENTRICITY_MAX_ERROR_DIP}",
            spec.name,
            spec.r_outer,
            spec.r_inner,
            spec.padding
        );
    }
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

fn strip_toml_comments(src: &str) -> String {
    src.lines()
        .map(|line| line.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Stage 6 Gate 1: Pure UI & design-system crates (`shell-ui`, `macos-kit`, `macos-kit-studio`)
/// must stay 100% free of direct `windows*` dependencies and retain `#![forbid(unsafe_code)]`.
#[test]
fn redline_pure_ui_crates_have_zero_windows_dependencies() {
    let crates_dir = workspace_crates_dir();
    let pure_crates = [
        ("shell-ui", "src/lib.rs"),
        ("macos-kit", "src/lib.rs"),
        ("macos-kit-studio", "src/main.rs"),
    ];

    let mut violations = Vec::new();
    for (crate_name, root_rs) in pure_crates {
        let toml_path = crates_dir.join(crate_name).join("Cargo.toml");
        let toml_raw = fs::read_to_string(&toml_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", toml_path.display()));
        let clean_toml = strip_toml_comments(&toml_raw);

        let mut in_deps_section = false;
        for (line_idx, raw_line) in clean_toml.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let header = line.trim_matches(|c| c == '[' || c == ']').trim();
                in_deps_section = header == "dependencies"
                    || header == "dev-dependencies"
                    || header == "build-dependencies"
                    || header.ends_with(".dependencies")
                    || header.ends_with(".dev-dependencies")
                    || header.ends_with(".build-dependencies");
                continue;
            }
            if !in_deps_section {
                continue;
            }
            if let Some((key, _)) = line.split_once('=') {
                let dep_name = key.trim().trim_matches('"').trim_matches('\'');
                if dep_name == "windows" || dep_name.starts_with("windows-") {
                    violations.push(format!(
                        "{}:{}: forbidden windows dependency `{dep_name}` in pure UI crate",
                        toml_path.display(),
                        line_idx + 1
                    ));
                }
            }
        }

        let rs_path = crates_dir.join(crate_name).join(root_rs);
        let rs_src = fs::read_to_string(&rs_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", rs_path.display()));
        if !rs_src.contains("#![forbid(unsafe_code)]") {
            violations.push(format!(
                "{}: missing `#![forbid(unsafe_code)]`",
                rs_path.display()
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "pure UI crate isolation redline violated: {violations:?}"
    );
}

/// Stage 6 Gate 2: No `Cargo.toml` in the workspace may depend on competing `windows-rs` UI,
/// windowing, rendering, or animation frameworks.
#[test]
fn redline_workspace_forbids_competing_windows_ui_crates() {
    let crates_dir = workspace_crates_dir();
    let workspace_root = crates_dir.parent().expect("workspace root");

    let mut manifests = vec![workspace_root.join("Cargo.toml")];
    if let Ok(entries) = fs::read_dir(&crates_dir) {
        for entry in entries.flatten() {
            let candidate = entry.path().join("Cargo.toml");
            if candidate.is_file() {
                manifests.push(candidate);
            }
        }
    }
    assert!(
        manifests.len() >= 6,
        "expected root + workspace crate Cargo.toml manifests, found {}",
        manifests.len()
    );

    let forbidden = [
        "windows-window",
        "windows-reactor",
        "windows-canvas",
        "windows-composition",
        "windows-animation",
    ];

    let mut violations = Vec::new();
    for manifest in manifests {
        let raw = fs::read_to_string(&manifest)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", manifest.display()));
        let clean = strip_toml_comments(&raw);
        for (line_idx, line) in clean.lines().enumerate() {
            for crate_name in forbidden {
                if line.contains(crate_name) {
                    violations.push(format!(
                        "{}:{}: forbidden competing windows UI crate `{crate_name}`",
                        manifest.display(),
                        line_idx + 1
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "competing windows-* UI crate redline violated: {violations:?}"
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

/// WPN Takeover Gate 1: Never write `PushNotifications\ToastEnabled` or per-app
/// `Notifications\Settings\<AUMID>\Enabled` — both cause `WpnUserService` to silently drop
/// notifications instead of merely suppressing native popup banners.
#[test]
fn redline_wpn_never_writes_drop_inducing_notification_registry_keys() {
    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        let lower = prod.to_ascii_lowercase();

        if lower.contains("pushnotifications\\toastenabled")
            || lower.contains("pushnotifications/toastenabled")
            || (lower.contains("pushnotifications") && lower.contains("toastenabled"))
            || lower.contains("\"toastenabled\"")
        {
            violations.push(format!(
                "{}: forbidden reference to PushNotifications\\ToastEnabled",
                path.display()
            ));
        }

        // Reject per-app `Notifications\Settings\<AUMID>\Enabled` writes (allowing only the
        // global `NOC_GLOBAL_SETTING_TOASTS_ENABLED` toggle under `Notifications\Settings`).
        let touches_notif_settings = lower.contains("notifications\\settings")
            || lower.contains("notifications\\\\settings")
            || lower.contains("notifications/settings");
        if touches_notif_settings {
            for (line_idx, line) in prod.lines().enumerate() {
                let line_lower = line.to_ascii_lowercase();
                if line_lower.contains("set_u32(\"enabled\"")
                    || line_lower.contains("set_u32( \"enabled\"")
                    || line_lower.contains("set_dword(\"enabled\"")
                    || line_lower.contains("\\settings\\") && line_lower.contains("\\enabled")
                {
                    violations.push(format!(
                        "{}:{}: forbidden per-app Notifications\\Settings\\<AUMID>\\Enabled write -> {}",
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
        "WPN notification registry safety redline violated: {violations:?}"
    );
}

/// WPN Takeover Gate 2: Single-source `wpndatabase.db` reader — `sqlite3_open_v2` is strictly
/// permitted ONLY inside `crates/shell-app/src/os_services/wpn/wpndb.rs`.
#[test]
fn redline_sqlite3_open_v2_confined_to_wpndb() {
    let crates_dir = workspace_crates_dir();
    let allowed_wpndb = crates_dir
        .join("shell-app")
        .join("src")
        .join("os_services")
        .join("wpn")
        .join("wpndb.rs");
    assert!(
        allowed_wpndb.is_file(),
        "expected single-source wpndb reader at {}",
        allowed_wpndb.display()
    );

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    assert!(!files.is_empty());

    let mut saw_allowed_wpndb = false;
    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        if path == allowed_wpndb {
            if prod.contains("sqlite3_open_v2") {
                saw_allowed_wpndb = true;
            }
            continue;
        }
        if prod.contains("sqlite3_open_v2") {
            violations.push(format!(
                "{} uses sqlite3_open_v2 outside crates/shell-app/src/os_services/wpn/wpndb.rs",
                path.display()
            ));
        }
    }

    assert!(
        saw_allowed_wpndb,
        "expected sqlite3_open_v2 to be present in {}",
        allowed_wpndb.display()
    );
    assert!(
        violations.is_empty(),
        "single-source sqlite3_open_v2 redline violated: {violations:?}"
    );
}

/// WPN Takeover Gate 3: `windows_link::link!` is strictly restricted to the explicit NTDLL
/// exception allowlist (`shell-win32/src/lib.rs`, `shell-app/src/os_services/raii_handles.rs`,
/// and `shell-app/src/os_services/wpn/wnf.rs`).
#[test]
fn redline_windows_link_confined_to_documented_allowlist() {
    let crates_dir = workspace_crates_dir();
    let allowlist = [
        crates_dir.join("shell-win32").join("src").join("lib.rs"),
        crates_dir
            .join("shell-app")
            .join("src")
            .join("os_services")
            .join("raii_handles.rs"),
        crates_dir
            .join("shell-app")
            .join("src")
            .join("os_services")
            .join("wpn")
            .join("wnf.rs"),
    ];
    let wnf_path = &allowlist[2];
    assert!(
        wnf_path.is_file(),
        "expected WNF module at {}",
        wnf_path.display()
    );

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    assert!(!files.is_empty());

    let mut saw_wnf_link = false;
    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        if !prod.contains("windows_link::link!") {
            continue;
        }
        if path == *wnf_path {
            saw_wnf_link = true;
        }
        if !allowlist.contains(&path) {
            violations.push(format!(
                "{} uses windows_link::link! outside the explicit NTDLL allowlist",
                path.display()
            ));
        }
    }

    assert!(
        saw_wnf_link,
        "expected windows_link::link! exception to be used in {}",
        wnf_path.display()
    );
    assert!(
        violations.is_empty(),
        "windows_link::link! allowlist redline violated: {violations:?}"
    );
}

/// Read-only `tray-readonly-tap` Gate 1 (Task 3.4):
/// 1. `WH_GETMESSAGE` is strictly confined to `crates/tray-tap-dll/src/` and
///    `crates/shell-win32/src/tray/tap_client.rs`.
/// 2. `SetWindowsHookExW` is strictly confined to the existing 3 low-level input hook files
///    (`shell-compositor/src/popover.rs`, `shell-win32/src/genie_hook.rs`,
///    `shell-win32/src/tray/popup_guard.rs`) plus `crates/tray-tap-dll/src/` and
///    `crates/shell-win32/src/tray/tap_client.rs`.
/// 3. Zero `CreateRemoteThread` anywhere in production code.
/// 4. Zero `WriteProcessMemory` anywhere outside frozen `crates/shell-win32/src/tray/core.rs`.
#[test]
fn redline_tray_tap_hook_and_injection_boundaries() {
    let crates_dir = workspace_crates_dir();
    let tap_dll_src = crates_dir.join("tray-tap-dll").join("src");
    let tap_client_rs = crates_dir
        .join("shell-win32")
        .join("src")
        .join("tray")
        .join("tap_client.rs");
    let frozen_tray_core_rs = crates_dir
        .join("shell-win32")
        .join("src")
        .join("tray")
        .join("core.rs");
    assert!(
        tap_client_rs.is_file(),
        "expected tray tap client at {}",
        tap_client_rs.display()
    );
    assert!(
        frozen_tray_core_rs.is_file(),
        "expected frozen tray core at {}",
        frozen_tray_core_rs.display()
    );

    let hook_allowlist = [
        crates_dir
            .join("shell-compositor")
            .join("src")
            .join("popover.rs"),
        crates_dir
            .join("shell-win32")
            .join("src")
            .join("genie_hook.rs"),
        crates_dir
            .join("shell-win32")
            .join("src")
            .join("tray")
            .join("popup_guard.rs"),
        tap_client_rs.clone(),
    ];

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    assert!(!files.is_empty());

    let mut saw_tap_client_getmsg = false;
    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        let in_tap_dll = path.starts_with(&tap_dll_src);
        let is_tap_client = path == tap_client_rs;

        if prod.contains("CreateRemoteThread") {
            violations.push(format!(
                "{}: forbidden CreateRemoteThread injection API",
                path.display()
            ));
        }

        if prod.contains("WriteProcessMemory") && path != frozen_tray_core_rs {
            violations.push(format!(
                "{}: forbidden WriteProcessMemory outside frozen tray/core.rs",
                path.display()
            ));
        }

        if prod.contains("WH_GETMESSAGE") {
            if is_tap_client {
                saw_tap_client_getmsg = true;
            }
            if !in_tap_dll && !is_tap_client {
                violations.push(format!(
                    "{}: WH_GETMESSAGE is strictly confined to tray-tap-dll and tray/tap_client.rs",
                    path.display()
                ));
            }
        }

        if prod.contains("SetWindowsHookExW") && !in_tap_dll && !hook_allowlist.contains(&path) {
            violations.push(format!(
                "{}: SetWindowsHookExW outside documented hook allowlist",
                path.display()
            ));
        }
    }

    assert!(
        saw_tap_client_getmsg,
        "expected WH_GETMESSAGE host hook setup in {}",
        tap_client_rs.display()
    );
    assert!(
        violations.is_empty(),
        "tray-readonly-tap hook/injection redline violated: {violations:?}"
    );
}

/// Read-only `tray-readonly-tap` Gate 2 (Task 3.4):
/// `crates/tray-tap-dll/Cargo.toml` must build a `cdylib` (`tray_tap.dll`) with minimal Win32
/// dependencies only — zero `wgpu`, `rune`, `tokio`, or workspace UI/shell crates.
#[test]
fn redline_tray_tap_dll_minimal_dependencies() {
    let toml_path = workspace_crates_dir().join("tray-tap-dll").join("Cargo.toml");
    assert!(
        toml_path.is_file(),
        "expected tray-tap-dll manifest at {}",
        toml_path.display()
    );
    let raw = fs::read_to_string(&toml_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", toml_path.display()));
    let clean = strip_toml_comments(&raw);

    let has_cdylib = clean.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("crate-type") && trimmed.contains("\"cdylib\"")
    });
    assert!(
        has_cdylib,
        "{} must declare a crate-type including \"cdylib\"",
        toml_path.display()
    );

    let forbidden_deps = [
        "wgpu",
        "rune",
        "tokio",
        "shell-ui",
        "shell-compositor",
        "shell-win32",
        "shell-app",
    ];
    let mut violations = Vec::new();
    let mut in_deps_section = false;
    for (line_idx, raw_line) in clean.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let header = line.trim_matches(|c| c == '[' || c == ']').trim();
            in_deps_section = header == "dependencies"
                || header == "dev-dependencies"
                || header == "build-dependencies"
                || header.ends_with(".dependencies")
                || header.ends_with(".dev-dependencies")
                || header.ends_with(".build-dependencies");
            continue;
        }
        if !in_deps_section {
            continue;
        }
        if let Some((key, _)) = line.split_once('=') {
            let dep_name = key.trim().trim_matches('"').trim_matches('\'');
            if forbidden_deps
                .iter()
                .any(|&f| dep_name == f || dep_name.starts_with(&format!("{f}-")))
            {
                violations.push(format!(
                    "{}:{}: forbidden heavy dependency `{dep_name}` in tray-tap-dll",
                    toml_path.display(),
                    line_idx + 1
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "tray-tap-dll minimal dependency redline violated: {violations:?}"
    );
}

/// Extracts inline backticked spans from Markdown text (ignoring fenced code blocks).
fn extract_markdown_backtick_spans(md: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (line_idx, raw_line) in md.lines().enumerate() {
        let trimmed = raw_line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let bytes = raw_line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let start = i + 1;
                if let Some(rel_end) = raw_line[start..].find('`') {
                    let span = raw_line[start..start + rel_end].trim();
                    if !span.is_empty() {
                        out.push((line_idx + 1, span.to_string()));
                    }
                    i = start + rel_end + 1;
                    continue;
                }
            }
            i += 1;
        }
    }
    out
}

/// Resolves whether a backticked workspace path from `AGENTS.md` exists on disk.
///
/// - Exact file paths (`foo.rs`, `docs/BAR.md`) must exist as exact files so deleted files renamed
///   to directory modules (e.g. stale `tray.rs` after moving to `tray/`) are caught immediately.
/// - Module directory paths ending in `/` (e.g. `crates/shell-win32/src/explorer_guard/`) match
///   either an existing directory (`foo/`) or a single-file Rust module (`foo.rs`).
fn agents_md_path_exists(repo_root: &Path, cargo_workspace_root: &Path, raw: &str) -> bool {
    let base = if raw.starts_with("crates/") || raw.starts_with("vendor/") {
        cargo_workspace_root
    } else {
        repo_root
    };

    if let Some(without_slash) = raw.strip_suffix('/') {
        let dir_path = base.join(without_slash);
        let rs_fallback = base.join(format!("{without_slash}.rs"));
        dir_path.is_dir() || rs_fallback.is_file()
    } else {
        let target = base.join(raw);
        if raw.ends_with(".rs") || raw.ends_with(".md") || raw.ends_with(".wgsl") {
            target.is_file()
        } else {
            target.exists()
        }
    }
}

/// Structure Optimization Gate (Task 4.6):
/// Every backticked path in `AGENTS.md` beginning with `crates/`, `docs/`, `.agents/`, or
/// `vendor/` must resolve to an existing file or module directory, and `AGENTS.md` itself must
/// stay within the post-ablation budget (`<= 2,500` chars, every line `<= 400` chars).
#[test]
fn redline_agents_md_paths_exist_and_size_budget_holds() {
    let crates_dir = workspace_crates_dir();
    let cargo_workspace_root = crates_dir.parent().expect("cargo workspace root");
    let repo_root = cargo_workspace_root
        .parent()
        .expect("WindowsEx repository root");
    let agents_md_path = repo_root.join("AGENTS.md");
    assert!(
        agents_md_path.is_file(),
        "expected repository AGENTS.md at {}",
        agents_md_path.display()
    );

    let raw = fs::read_to_string(&agents_md_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", agents_md_path.display()));
    let char_count = raw.chars().count();
    assert!(
        char_count <= 2_500,
        "AGENTS.md exceeds 2,500-character budget: {char_count} chars"
    );

    let mut long_lines = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let len = line.chars().count();
        if len > 400 {
            long_lines.push(format!("line {} has {len} chars (> 400)", idx + 1));
        }
    }
    assert!(
        long_lines.is_empty(),
        "AGENTS.md exceeds 400-char single-line limit: {long_lines:?}"
    );

    let mut missing = Vec::new();
    for (line_no, span) in extract_markdown_backtick_spans(&raw) {
        let is_tracked_prefix = span.starts_with("crates/")
            || span.starts_with("docs/")
            || span.starts_with(".agents/")
            || span.starts_with("vendor/");
        if !is_tracked_prefix {
            continue;
        }
        // Skip glob patterns or placeholders such as `crates/*/src/**/*.rs` or `<AUMID>`.
        if span.contains(char::is_whitespace)
            || span.contains('*')
            || span.contains('<')
            || span.contains('>')
            || span.contains('{')
            || span.contains('}')
        {
            continue;
        }
        if !agents_md_path_exists(repo_root, cargo_workspace_root, &span) {
            missing.push(format!("AGENTS.md:{line_no}: missing path `{span}`"));
        }
    }

    assert!(
        missing.is_empty(),
        "AGENTS.md path anti-rot check failed: {missing:?}"
    );

    // Negative check: a stale file path whose module was split into a directory must fail.
    assert!(
        !agents_md_path_exists(repo_root, cargo_workspace_root, "crates/shell-win32/src/tray.rs"),
        "stale file path crates/shell-win32/src/tray.rs must be rejected"
    );
    assert!(
        agents_md_path_exists(repo_root, cargo_workspace_root, "crates/shell-win32/src/tray/"),
        "directory module path crates/shell-win32/src/tray/ must be accepted"
    );

    // Typed Rust constant invariants replacing markdown-text checks.
    const {
        assert!(shell_ui::CONTROL_CENTER_TOTAL_HEIGHT_DIP == 462.0);
        assert!(shell_ui::MENUBAR_LIGHT_LUMA_HIGH > shell_ui::MENUBAR_LIGHT_LUMA_LOW);
    }
    assert!(shell_ui::MotionConfig::default().tunables.reduce_motion_fade_ms <= 80);
}

/// Computes lowercase hex SHA-256 over LF-normalized bytes (`\r\n` -> `\n`) with zero external crates.
fn lf_normalized_sha256_hex(raw: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
        0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
        0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
        0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
        0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
        0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
        0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
        0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
        0xc671_78f2,
    ];

    let mut msg = Vec::with_capacity(raw.len() + 64);
    let mut i = 0usize;
    while i < raw.len() {
        if raw[i] == b'\r' && i + 1 < raw.len() && raw[i + 1] == b'\n' {
            msg.push(b'\n');
            i += 2;
        } else {
            msg.push(raw[i]);
            i += 1;
        }
    }

    let bit_len = (msg.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut h: [u32; 8] = [
        0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab,
        0x5be0_cd19,
    ];

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (idx, word) in w[..16].iter_mut().enumerate() {
            let off = idx * 4;
            *word = u32::from_be_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        for idx in 16..64 {
            let s0 = w[idx - 15].rotate_right(7) ^ w[idx - 15].rotate_right(18) ^ (w[idx - 15] >> 3);
            let s1 = w[idx - 2].rotate_right(17) ^ w[idx - 2].rotate_right(19) ^ (w[idx - 2] >> 10);
            w[idx] = w[idx - 16]
                .wrapping_add(s0)
                .wrapping_add(w[idx - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for idx in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[idx])
                .wrapping_add(w[idx]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

/// Gate 11: Frozen legacy `crates/shell-win32/src/tray/core.rs` must remain byte-for-byte
/// untouched (LF-normalized SHA-256 locked).
#[test]
fn redline_frozen_tray_core_sha256_unchanged() {
    const EXPECTED_SHA256: &str =
        "aa18889be26e408db00406c7047f733d1c714ec0cad0c6823b6a70834d8f6c04";
    let path = workspace_crates_dir()
        .join("shell-win32")
        .join("src")
        .join("tray")
        .join("core.rs");
    let raw = fs::read(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    let actual = lf_normalized_sha256_hex(&raw);
    assert_eq!(
        actual, EXPECTED_SHA256,
        "frozen tray/core.rs modified! actual sha256={actual}"
    );
}

/// Gate 12: Vendored `vendor/rune/crates/rune/src/shaders/shader.wgsl` must never diverge
/// from upstream (preserves upstream precompiled DXBC/Metal hashes without blocking upstream updates).
#[test]
fn redline_vendor_rune_uber_shader_wgsl_unchanged() {
    let vendor_rune = workspace_crates_dir()
        .parent()
        .expect("cargo workspace root")
        .join("vendor")
        .join("rune");
    let rel_shader = "crates/rune/src/shaders/shader.wgsl";
    assert!(
        vendor_rune.join(rel_shader).is_file(),
        "expected vendor/rune uber shader at {}",
        vendor_rune.join(rel_shader).display()
    );

    let status_out = std::process::Command::new("git")
        .arg("-C")
        .arg(&vendor_rune)
        .args(["status", "--porcelain", "--", rel_shader])
        .output()
        .expect("run git status on vendor/rune uber shader.wgsl");
    assert!(
        status_out.status.success(),
        "git status on vendor/rune uber shader.wgsl failed: {}",
        String::from_utf8_lossy(&status_out.stderr)
    );
    let dirty = String::from_utf8_lossy(&status_out.stdout);
    assert!(
        dirty.trim().is_empty(),
        "vendor/rune uber shader.wgsl has uncommitted local modifications:\n{dirty}"
    );

    let has_upstream = std::process::Command::new("git")
        .arg("-C")
        .arg(&vendor_rune)
        .args(["rev-parse", "--verify", "--quiet", "refs/remotes/upstream/dev"])
        .status()
        .is_ok_and(|s| s.success());
    if has_upstream {
        let diff_out = std::process::Command::new("git")
            .arg("-C")
            .arg(&vendor_rune)
            .args([
                "diff",
                "--name-only",
                "refs/remotes/upstream/dev",
                "--",
                rel_shader,
            ])
            .output()
            .expect("run git diff against refs/remotes/upstream/dev for uber shader.wgsl");
        assert!(
            diff_out.status.success(),
            "git diff against upstream/dev failed: {}",
            String::from_utf8_lossy(&diff_out.stderr)
        );
        let diverged = String::from_utf8_lossy(&diff_out.stdout);
        assert!(
            diverged.trim().is_empty(),
            "vendor/rune uber shader.wgsl diverges from refs/remotes/upstream/dev:\n{diverged}"
        );
    }
}

/// Gate 13: Never kill `explorer.exe` or write `Winlogon` registry keys in production code.
#[test]
fn redline_never_kills_explorer_or_writes_winlogon() {
    let crates_dir = workspace_crates_dir();
    let controls_rs = crates_dir.join("shell-win32").join("src").join("controls.rs");
    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    assert!(!files.is_empty());

    let mut saw_controls_guard = false;
    let mut violations = Vec::new();
    for path in files {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(&path).expect("read production .rs"),
        );
        let lower = prod.to_ascii_lowercase();

        if path == controls_rs {
            if prod.contains("is_protected_system_process") && lower.contains("\"explorer.exe\"") {
                saw_controls_guard = true;
            }
        } else {
            let touches_winlogon_key = lower.contains("currentversion\\winlogon")
                || lower.contains("currentversion\\\\winlogon")
                || lower.contains("currentversion/winlogon")
                || (lower.contains("winlogon")
                    && !lower.contains("usewinlogoncredentials")
                    && (lower.contains("local_machine")
                        || lower.contains("hklm")
                        || lower.contains("windows nt")));
            if touches_winlogon_key {
                violations.push(format!(
                    "{}: forbidden Winlogon registry reference",
                    path.display()
                ));
            }
        }

        if lower.contains("taskkill") && lower.contains("explorer") {
            violations.push(format!("{}: forbidden taskkill + explorer", path.display()));
        }

        if prod.contains("TerminateProcess") && path != controls_rs {
            violations.push(format!(
                "{}: TerminateProcess strictly confined to controls.rs safe guard",
                path.display()
            ));
        }
    }

    assert!(
        saw_controls_guard,
        "expected is_protected_system_process rejecting explorer.exe in {}",
        controls_rs.display()
    );
    assert!(
        violations.is_empty(),
        "explorer.exe / Winlogon safety redline violated: {violations:?}"
    );
}

/// Gate 14: `ExplorerGuard` preserves all 4 fail-safe restoration paths (`panic::set_hook`,
/// `SetConsoleCtrlHandler`, `Drop`, `RegisterHotKey` calling `emergency_restore_all`) and CLI
/// headless flags bypass live shell takeover (`is_headless`).
#[test]
fn redline_explorer_guard_four_failsafe_paths_and_headless_safety() {
    let eg_files = module_sources("shell-win32", "explorer_guard");
    assert!(
        !eg_files.is_empty(),
        "expected crates/shell-win32/src/explorer_guard/ module"
    );
    let mut combined = String::new();
    for path in &eg_files {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(path).expect("read explorer_guard source"),
        );
        combined.push_str(&prod);
        combined.push('\n');
    }

    for required in [
        "std::panic::set_hook",
        "SetConsoleCtrlHandler",
        "impl Drop for ExplorerGuard",
        "RegisterHotKey",
        "emergency_restore_all",
    ] {
        assert!(
            combined.contains(required),
            "explorer_guard missing required fail-safe element `{required}`"
        );
    }

    let crates_dir = workspace_crates_dir();
    let cli_rs = crates_dir.join("shell-app").join("src").join("cli.rs");
    let cli_prod = strip_comments_and_inline_tests(&fs::read_to_string(&cli_rs).expect("cli.rs"));
    for flag in [
        "\"--snap\"",
        "\"--tree\"",
        "\"--list-windows\"",
        "\"--desktop\"",
        "\"--script\"",
        "\"--list-tray\"",
    ] {
        assert!(
            cli_prod.contains(flag),
            "cli.rs headless/console detection missing flag {flag}"
        );
    }
    assert!(
        cli_prod.contains("pub fn is_headless"),
        "cli.rs must define pub fn is_headless"
    );

    let main_rs = crates_dir.join("shell-app").join("src").join("main.rs");
    let main_prod = strip_comments_and_inline_tests(&fs::read_to_string(&main_rs).expect("main.rs"));
    assert!(
        main_prod.contains("let is_headless = cli.is_headless();"),
        "shell-app/src/main.rs must resolve cli.is_headless() early"
    );
    assert!(
        main_prod.contains("!is_headless"),
        "shell-app/src/main.rs must gate live shell takeover behind !is_headless"
    );
}

/// Gate 15: Workspace `Cargo.toml` alignment — all crate manifests use `windows* = { workspace = true }`,
/// `shell-win32` stays decoupled from WinRT/CoreAudio features, and root `Cargo.toml` enforces
/// `[profile.dev] debug = "line-tables-only"` plus complete `[patch.crates-io]` parity with `vendor/rune`.
#[test]
fn redline_workspace_windows_version_alignment_and_manifest_hygiene() {
    let crates_dir = workspace_crates_dir();
    let workspace_root = crates_dir.parent().expect("cargo workspace root");
    let mut violations = Vec::new();

    for entry in fs::read_dir(&crates_dir).expect("read crates dir").flatten() {
        let manifest = entry.path().join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let clean = strip_toml_comments(&fs::read_to_string(&manifest).expect("read crate Cargo.toml"));
        for (line_idx, raw_line) in clean.lines().enumerate() {
            let line = raw_line.trim();
            if let Some((key, val)) = line.split_once('=') {
                let dep = key.trim().trim_matches('"').trim_matches('\'');
                if matches!(
                    dep,
                    "windows"
                        | "windows-collections"
                        | "windows-core"
                        | "windows-link"
                        | "windows-registry"
                        | "windows-threading"
                        | "windows-version"
                ) && !val.contains("workspace = true")
                {
                    violations.push(format!(
                        "{}:{}: `{dep}` must use `workspace = true`",
                        manifest.display(),
                        line_idx + 1
                    ));
                }
            }
        }
    }

    let win32_toml =
        strip_toml_comments(&fs::read_to_string(crates_dir.join("shell-win32").join("Cargo.toml")).expect("shell-win32 Cargo.toml"));
    for forbidden_feat in [
        "ApplicationModel",
        "Media_Control",
        "Devices_Radios",
        "Win32_Media_Audio",
        "UI_Notifications",
        "System_WinRT",
    ] {
        if win32_toml.contains(forbidden_feat) {
            violations.push(format!(
                "shell-win32/Cargo.toml must stay decoupled from WinRT/CoreAudio feature `{forbidden_feat}`"
            ));
        }
    }

    let root_toml =
        strip_toml_comments(&fs::read_to_string(workspace_root.join("Cargo.toml")).expect("root Cargo.toml"));
    if !root_toml.contains("debug = \"line-tables-only\"") {
        violations.push("rune-mac-shell/Cargo.toml must keep `debug = \"line-tables-only\"` under [profile.dev]".to_string());
    }

    let vendor_toml = strip_toml_comments(
        &fs::read_to_string(workspace_root.join("vendor").join("rune").join("Cargo.toml"))
            .expect("vendor/rune/Cargo.toml"),
    );
    let parse_patch_keys = |toml_src: &str| -> Vec<String> {
        let mut keys = Vec::new();
        let mut in_patch = false;
        for raw in toml_src.lines() {
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                in_patch = line == "[patch.crates-io]";
                continue;
            }
            if in_patch && let Some((k, _)) = line.split_once('=') {
                keys.push(k.trim().to_string());
            }
        }
        keys
    };
    let vendor_patches = parse_patch_keys(&vendor_toml);
    let root_patches = parse_patch_keys(&root_toml);
    assert!(!vendor_patches.is_empty(), "expected [patch.crates-io] in vendor/rune/Cargo.toml");
    for k in vendor_patches {
        if !root_patches.contains(&k) {
            violations.push(format!(
                "rune-mac-shell/Cargo.toml [patch.crates-io] missing mirrored vendor/rune entry `{k}`"
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "workspace manifest / windows alignment redline violated: {violations:?}"
    );
}

/// Gate 16: `apply_bento_card_border` is strictly scoped to Control Center cards
/// (`crates/shell-ui/src/popover/control_center*.rs`).
#[test]
fn redline_bento_card_border_scoped_to_control_center() {
    let crates_dir = workspace_crates_dir();
    let colors_rs = crates_dir.join("shell-ui").join("src").join("colors.rs");
    let lib_rs = crates_dir.join("shell-ui").join("src").join("lib.rs");
    let cc_main = crates_dir.join("shell-ui").join("src").join("popover").join("control_center.rs");
    let cc_sheets = crates_dir
        .join("shell-ui")
        .join("src")
        .join("popover")
        .join("control_center_sheets.rs");

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    let mut violations = Vec::new();
    for path in files {
        if path == colors_rs || path == lib_rs || path == cc_main || path == cc_sheets {
            continue;
        }
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(&path).expect("read production .rs"),
        );
        if prod.contains("apply_bento_card_border") {
            violations.push(format!(
                "{}: apply_bento_card_border is strictly scoped to Control Center modules",
                path.display()
            ));
        }
    }
    assert!(
        violations.is_empty(),
        "Bento card border scope redline violated: {violations:?}"
    );
}

/// Gate 17: DirectComposition / `WS_EX_LAYERED` / `OleInitialize` LIFO teardown / `WM_CAPTURECHANGED`
/// self-capture invariants.
#[test]
fn redline_dcomp_backdrop_and_ole_teardown_invariants() {
    let crates_dir = workspace_crates_dir();

    let backdrop_rs = crates_dir.join("shell-compositor").join("src").join("backdrop.rs");
    let backdrop_prod = strip_comments_and_inline_tests(&fs::read_to_string(&backdrop_rs).expect("backdrop.rs"));
    assert!(
        backdrop_prod.contains("D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT"),
        "backdrop.rs must clamp ColorMatrix output via D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT"
    );

    let style_rs = crates_dir.join("shell-compositor").join("src").join("window_style.rs");
    let style_prod = strip_comments_and_inline_tests(&fs::read_to_string(&style_rs).expect("window_style.rs"));
    for fn_name in ["configure_menubar_overlay_window", "configure_spotlight_window"] {
        let start = style_prod
            .find(fn_name)
            .unwrap_or_else(|| panic!("missing {fn_name} in window_style.rs"));
        let body_end = style_prod[start..].find('}').unwrap_or(style_prod.len() - start);
        let slice = &style_prod[start..start + body_end];
        let args_start = slice
            .find("apply_overlay_styles(")
            .unwrap_or_else(|| panic!("{fn_name} must call apply_overlay_styles"));
        let args_end = slice[args_start..].find(')').expect("args closing paren");
        let args_parts: Vec<&str> = slice[args_start + "apply_overlay_styles(".len()..args_start + args_end]
            .split(',')
            .map(str::trim)
            .collect();
        assert!(
            args_parts.len() >= 4 && args_parts[3] == "false",
            "{fn_name} must pass layered=false to strip WS_EX_LAYERED on HostBackdrop overlays, got {:?}",
            args_parts
        );
    }

    let main_rs = crates_dir.join("shell-app").join("src").join("main.rs");
    let main_prod = strip_comments_and_inline_tests(&fs::read_to_string(&main_rs).expect("main.rs"));
    let ole_pos = main_prod
        .find("OleThreadGuard::init()")
        .expect("OleThreadGuard::init() missing in main.rs");
    let cleanup_pos = main_prod
        .find("release_thread_backdrop_state()")
        .expect("release_thread_backdrop_state() missing in main.rs");
    assert!(
        ole_pos < cleanup_pos,
        "OleThreadGuard::init() must be constructed BEFORE ThreadBackdropCleanupGuard (LIFO drop order)"
    );

    let menu_surface_rs = crates_dir
        .join("shell-compositor")
        .join("src")
        .join("hit_test")
        .join("menu_surface.rs");
    let ms_prod =
        strip_comments_and_inline_tests(&fs::read_to_string(&menu_surface_rs).expect("menu_surface.rs"));
    let cap_pos = ms_prod
        .find("WM_CAPTURECHANGED |")
        .expect("WM_CAPTURECHANGED handler missing in menu_surface.rs");
    let cap_slice = &ms_prod[cap_pos..(cap_pos + 320).min(ms_prod.len())];
    assert!(
        cap_slice.contains("lparam.0 == hwnd.0 as isize"),
        "WM_CAPTURECHANGED must ignore synchronous winit self-capture (lparam.0 == hwnd.0 as isize)"
    );
}

/// Gate 18: OS MTA thread pool (`thread_pool.rs` and `submit_mta` callers) must never initialize
/// STA COM (`COINIT_APARTMENTTHREADED` or `OleInitialize`).
#[test]
fn redline_mta_pool_forbids_sta_com_init() {
    let crates_dir = workspace_crates_dir();
    let pool_rs = crates_dir
        .join("shell-app")
        .join("src")
        .join("os_services")
        .join("thread_pool.rs");
    let pool_prod = strip_comments_and_inline_tests(&fs::read_to_string(&pool_rs).expect("thread_pool.rs"));
    assert!(
        !pool_prod.contains("COINIT_APARTMENTTHREADED") && !pool_prod.contains("OleInitialize"),
        "thread_pool.rs must never initialize STA COM"
    );

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    let mut violations = Vec::new();
    for path in files {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(&path).expect("read production .rs"),
        );
        if prod.contains("submit_mta")
            && (prod.contains("COINIT_APARTMENTTHREADED") || prod.contains("OleInitialize"))
        {
            violations.push(format!(
                "{}: file mixing submit_mta with STA COM init",
                path.display()
            ));
        }
    }
    assert!(
        violations.is_empty(),
        "MTA pool STA isolation redline violated: {violations:?}"
    );
}

/// Gate 19: Forbid fake zero-blur `y: 1.0` inset top highlights and empty `'○'` radio circles
/// in menu check gutters.
#[test]
fn redline_no_fake_inset_highlight_or_empty_radio_menu_circles() {
    let crates_dir = workspace_crates_dir();
    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir.join("shell-ui").join("src"), &mut files);
    collect_prod_rs_files(&crates_dir.join("macos-kit").join("src"), &mut files);
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in &files {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(path).expect("read UI .rs"),
        );
        let mut from = 0usize;
        while let Some(rel) = prod[from..].find("Shadow {") {
            let start = from + rel;
            let end = prod[start..]
                .find('}')
                .map(|off| start + off + 1)
                .unwrap_or(prod.len());
            let block = &prod[start..end];
            if block.contains("inset: true")
                && block.contains("blur: 0.0")
                && block.contains("y: 1.0")
            {
                violations.push(format!(
                    "{}: forbidden zero-blur inset y:1.0 top highlight hack",
                    path.display()
                ));
            }
            from = end;
        }
    }

    for menu_path in [
        crates_dir.join("shell-ui").join("src").join("popover").join("menu.rs"),
        crates_dir.join("macos-kit").join("src").join("overlays").join("menu.rs"),
    ] {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(&menu_path).expect("read menu.rs"),
        );
        if prod.contains('○') {
            violations.push(format!(
                "{}: menu check gutter must render checkmark or blank, never '○'",
                menu_path.display()
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "UI shadow / menu gutter redline violated: {violations:?}"
    );
}

fn collect_shell_ui_rel(path: &Path, ui_src: &Path) -> String {
    path.strip_prefix(ui_src)
        .expect("under shell-ui/src")
        .to_string_lossy()
        .replace('\\', "/")
}

/// Gate 20 (Post-Ablation Failure-Mode Conversion #1):
/// Ratchet `srgb_rgba(` (outside `colors.rs`) and `Spring::new(` (outside `motion.rs` /
/// `motion_config.rs`) inside `crates/shell-ui/src/` so newly added views or popovers never scatter
/// inline RGBA literals or hardcoded springs (observed in 9/9 ablation Task 1 replicates).
#[test]
fn redline_shell_ui_views_ratchet_inline_srgb_rgba_and_spring_literals() {
    let ui_src = workspace_crates_dir().join("shell-ui").join("src");
    let mut files = Vec::new();
    collect_prod_rs_files(&ui_src, &mut files);
    files.sort();
    assert!(!files.is_empty());

    let srgb_caps: &[(&str, usize)] = &[
        ("apps_launcher.rs", 1),
        ("dock.rs", 21),
        ("menubar.rs", 5),
        ("optical_lab/pipeline.rs", 12),
        ("popover/control_center.rs", 22),
        ("popover/control_center_sheets.rs", 23),
        ("popover/menu.rs", 1),
        ("popover/notification.rs", 7),
        ("popover/render.rs", 3),
        ("popover/window_fan.rs", 7),
        ("toast_banner.rs", 1),
    ];
    let spring_caps: &[(&str, usize)] = &[
        ("apps_launcher.rs", 2),
        ("dock.rs", 1),
        ("popover/control_center.rs", 2),
        ("state/dock.rs", 2),
        ("state/dock_motion.rs", 1),
        ("toast_banner.rs", 1),
    ];

    let mut violations = Vec::new();
    for path in &files {
        let rel = collect_shell_ui_rel(path, &ui_src);
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(path).expect("read shell-ui production .rs"),
        );

        if rel != "colors.rs" {
            let count = prod.matches("srgb_rgba(").count();
            let cap = srgb_caps
                .iter()
                .find(|(k, _)| *k == rel)
                .map_or(0, |(_, v)| *v);
            if count > cap {
                violations.push(format!(
                    "shell-ui/src/{rel}: {count} `srgb_rgba(` calls exceed ratchet ceiling {cap}; centralize in colors.rs"
                ));
            }
        }

        if rel != "motion.rs" && rel != "motion_config.rs" {
            let count = prod.matches("Spring::new(").count();
            let cap = spring_caps
                .iter()
                .find(|(k, _)| *k == rel)
                .map_or(0, |(_, v)| *v);
            if count > cap {
                violations.push(format!(
                    "shell-ui/src/{rel}: {count} `Spring::new(` calls exceed ratchet ceiling {cap}; centralize in motion.rs"
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "shell-ui inline RGBA/Spring ratchet violated: {violations:?}"
    );
}

fn find_non_interactive_popover_hover_statements(rel: &str, prod: &str) -> Vec<String> {
    const INTERACTIVE_MARKERS: &[&str] = &[
        ".hit()",
        ".hit(",
        ".on_press(",
        ".on_click(",
        ".on_down(",
        ".on_up(",
        ".on_right_click(",
        ".on_drag(",
        ".on_hover(",
        ".press(",
        ".press_scale(",
    ];
    let mut bad = Vec::new();
    for stmt in prod.split(';') {
        if !stmt.contains(".hover(") {
            continue;
        }
        let has_interactive = INTERACTIVE_MARKERS.iter().any(|m| stmt.contains(m));
        let is_legacy_notification_card =
            rel == "popover/notification.rs" && stmt.contains("nc-card-") && stmt.contains("body_click_row");
        if !has_interactive && !is_legacy_notification_card {
            let compact: String = stmt.split_whitespace().collect::<Vec<_>>().join(" ");
            let preview: String = compact.chars().take(120).collect();
            bad.push(format!("shell-ui/src/{rel}: non-interactive `.hover(...)` in `{preview}`"));
        }
    }
    bad
}

/// Gate 21 (Post-Ablation Failure-Mode Conversion #2):
/// Any popover element styled with `.hover(...)` in `crates/shell-ui/src/popover/` must declare an
/// interactive hit/press/hover handler so static display rows never show misleading hover states
/// (observed in 4/9 ablation Task 1 replicates).
#[test]
fn redline_popover_hover_elements_must_be_interactive() {
    // Negative self-test: static row with `.hover(...)` and no interaction must fail.
    let bad_sample = r#"let row = el().key("battery-app-row-0").hover(hover_bg).child(text("App"));"#;
    assert!(
        !find_non_interactive_popover_hover_statements("popover/battery.rs", bad_sample).is_empty(),
        "negative self-test failed: static .hover() sample must trigger violation"
    );
    let good_sample = r#"let row = el().key("battery-switch").hover(hover_bg).hit().on_press(|_| {});"#;
    assert!(
        find_non_interactive_popover_hover_statements("popover/battery.rs", good_sample).is_empty(),
        "positive self-test failed: interactive .hover() sample must pass"
    );

    let ui_src = workspace_crates_dir().join("shell-ui").join("src");
    let popover_dir = ui_src.join("popover");
    let mut files = Vec::new();
    collect_prod_rs_files(&popover_dir, &mut files);
    files.sort();
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in &files {
        let rel = collect_shell_ui_rel(path, &ui_src);
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(path).expect("read popover production .rs"),
        );
        violations.extend(find_non_interactive_popover_hover_statements(&rel, &prod));
    }

    assert!(
        violations.is_empty(),
        "popover non-interactive .hover(...) redline violated: {violations:?}"
    );
}

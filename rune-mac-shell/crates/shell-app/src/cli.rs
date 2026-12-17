//! Command-line argument parsing for `rune-mac-shell` (`shell-app`).
//!
//! Strips `shell-app`-specific flags (`--hide-desktop-icons`, `--keep-taskbar`,
//! `--launcher-hotkey <SPEC>`, `--list-tray`, `-h`/`--help`) while forwarding all Rune
//! tooling/runtime flags (`--snap`, `--tree`, `--list-windows`, `--window`, `--scene`, `--at`,
//! `--settle`, `--size`, `--scale`, `--theme`, `--desktop`, etc.) intact to
//! `rune::try_run_windows_with_args`.

use shell_ui::UiLocale;
use shell_win32::{HotkeySpec, Result as Win32Result, parse_hotkey_spec};

/// Default global hotkey for the Spotlight launcher (`Alt+Space`).
pub const DEFAULT_LAUNCHER_HOTKEY: &str = "Alt+Space";

/// Default settle duration (ms) after Dock Frame 0 when `--benchmark-startup` is passed without
/// an explicit millisecond value.
pub const DEFAULT_BENCHMARK_SETTLE_MS: u64 = 1_000;

/// Returns `true` when raw CLI arguments request terminal/diagnostic output (help, version,
/// headless tooling flags such as `--snap`/`--tree`/`--list-windows`/`--desktop`/`--script`,
/// `--startup-metrics`, `--benchmark-startup`, or `--debug-log`).
///
/// Used at the very start of `fn main()` in Release `windows_subsystem = "windows"` builds to call
/// `AttachConsole(ATTACH_PARENT_PROCESS)` strictly on demand so double-clicking `shell-app.exe`
/// opens zero console window while CLI invocations still print to the invoking terminal.
pub fn should_attach_parent_console<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|raw| {
        let arg = raw.as_ref();
        matches!(
            arg,
            "-h"
                | "--help"
                | "-V"
                | "--version"
                | "--debug-log"
                | "--startup-metrics"
                | "--benchmark-startup"
                | "--snap"
                | "--tree"
                | "--list-windows"
                | "--list-tray"
                | "--dump-diag"
                | "--restore"
                | "--widget-audit"
                | "--list-scenes"
                | "--script"
                | "--trace"
                | "--strip"
                | "--video"
                | "--html"
                | "--desktop"
                | "--out"
                | "--first-pixels"
        ) || arg.starts_with("--benchmark-startup=")
            || arg.starts_with("--snap=")
            || arg.starts_with("--tree=")
            || arg.starts_with("--desktop=")
            || arg.starts_with("--script=")
            || arg.starts_with("--trace=")
            || arg.starts_with("--strip=")
            || arg.starts_with("--video=")
            || arg.starts_with("--html=")
            || arg.starts_with("--out=")
    })
}

/// Parsed `shell-app` CLI configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCliArgs {
    /// Hide desktop icon `SysListView32` in addition to the Explorer taskbar.
    pub hide_desktop_icons: bool,
    /// Keep the native Windows taskbar visible (useful for safe side-by-side testing).
    pub keep_taskbar: bool,
    /// Skip `SHAppBarMessage(ABM_NEW)` / `SPI_SETWORKAREA` registration in live mode (safe soak mode).
    pub no_appbar: bool,
    /// Disable WPN notification takeover & native toast suppression (rollback flag; restores any
    /// stale `wpn_suppress.json` marker on startup).
    pub no_wpn_takeover: bool,
    /// Disable the read-only `tray_tap.dll` `Shell_TrayWnd` bypass (rollback flag; forces the
    /// injection-free `NotifyIconSettings` / UIA tray pipeline with zero DLL loading).
    pub no_tray_tap: bool,
    /// Global hotkey specification for Spotlight Search (default `"Alt+Space"`).
    pub launcher_hotkey: String,
    /// Optional explicit UI language override (`--lang zh-CN`, `--lang zh-TW`, `--lang zh-HK`,
    /// `--lang en-US`, or legacy short codes `zh`/`zh-tw`/`zh-hk`/`en`).
    pub lang: Option<String>,
    /// Enable verbose `INFO` diagnostic file logging (`%TEMP%\rune-mac-shell.log`) in Release builds.
    pub debug_log: bool,
    /// Mirror structured `[startup-metrics]` lines to stdout in addition to the shell log.
    pub startup_metrics: bool,
    /// Run a bounded live startup benchmark: measure real Frame-0 milestones and post-Frame-0
    /// `max_frame_stall_ms` for `Some(settle_ms)` after Dock Frame 0, print `[startup-metrics]`,
    /// then exit cleanly.
    pub benchmark_startup_ms: Option<u64>,
    /// Print help text and exit without modifying Explorer state.
    pub show_help: bool,
    /// Print version string and exit without modifying Explorer state.
    pub show_version: bool,
    /// Read-only System Tray diagnostic (`--list-tray`): print every raw `ToolbarWindow32` button
    /// (container, owner `HWND`/`PID`/exe/class, `uID`, `fsState`, `dwState`, `hIcon`, decoded pixel
    /// ratio, registry `IsPromoted`, final `Kept(Pinned|Collapsible)` / `Filtered(reason)`) and exit
    /// without hiding the taskbar, registering AppBars, or touching the work area.
    pub list_tray: bool,
    /// Print the live multi-monitor/window-ecology/flight-recorder diagnostic bundle and save
    /// `%TEMP%\rune-mac-shell-diag.txt`, exiting cleanly without altering taskbar or work area.
    pub dump_diag: bool,
    /// Standalone desktop recovery (`--restore`): shows all hidden Explorer primary & secondary
    /// taskbars, clears any orphaned top MenuBar work-area inset across all displays, refreshes
    /// maximized windows, and exits cleanly without touching `explorer.exe`.
    pub restore_desktop: bool,
    /// Enable desktop Widget Dev Mode (`--widget-dev`: per-card health/render telemetry pills,
    /// inline trap cards, W caliper toggle, 4-tab Inspector, and hot-reload).
    pub widget_dev: bool,
    /// Headless widget audit command (`--widget-audit <inspect|matrix|sim> ...`).
    pub widget_audit_args: Option<Vec<String>>,
    /// Remaining arguments forwarded verbatim to Rune.
    pub rune_args: Vec<String>,
}

impl ShellCliArgs {
    /// Parses arguments from `std::env::args().skip(1)`.
    #[allow(dead_code)]
    pub fn from_env() -> Self {
        Self::parse(std::env::args().skip(1))
    }

    /// Parses an arbitrary iterator of CLI arguments (pure, unit-testable).
    pub fn parse<I, S>(iter: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut hide_desktop_icons = false;
        let mut keep_taskbar = false;
        let mut no_appbar = false;
        let mut no_wpn_takeover = false;
        let mut no_tray_tap = false;
        let mut launcher_hotkey = DEFAULT_LAUNCHER_HOTKEY.to_string();
        let mut lang: Option<String> = None;
        let mut debug_log = false;
        let mut startup_metrics = false;
        let mut benchmark_startup_ms: Option<u64> = None;
        let mut show_help = false;
        let mut show_version = false;
        let mut list_tray = false;
        let mut dump_diag = false;
        let mut restore_desktop = false;
        let mut widget_dev = false;
        let mut widget_audit_args: Option<Vec<String>> = None;
        let mut rune_args = Vec::new();

        let mut it = iter.into_iter();
        while let Some(raw) = it.next() {
            let arg = raw.into();
            if let Some(spec) = arg.strip_prefix("--launcher-hotkey=") {
                if !spec.trim().is_empty() {
                    launcher_hotkey = spec.trim().to_string();
                }
                continue;
            }
            if let Some(code) = arg.strip_prefix("--lang=") {
                if !code.trim().is_empty() {
                    lang = Some(code.trim().to_string());
                }
                continue;
            }
            if let Some(ms_str) = arg.strip_prefix("--benchmark-startup=") {
                let parsed = ms_str
                    .trim()
                    .parse::<u64>()
                    .unwrap_or(DEFAULT_BENCHMARK_SETTLE_MS)
                    .clamp(100, 30_000);
                benchmark_startup_ms = Some(parsed);
                startup_metrics = true;
                continue;
            }
            match arg.as_str() {
                "--hide-desktop-icons" => hide_desktop_icons = true,
                "--keep-taskbar" => keep_taskbar = true,
                "--no-appbar" => no_appbar = true,
                "--no-wpn-takeover" => no_wpn_takeover = true,
                "--no-tray-tap" => no_tray_tap = true,
                "--debug-log" => debug_log = true,
                "--startup-metrics" => startup_metrics = true,
                "--benchmark-startup" => {
                    benchmark_startup_ms = Some(DEFAULT_BENCHMARK_SETTLE_MS);
                    startup_metrics = true;
                }
                "--launcher-hotkey" => {
                    if let Some(next_val) = it.next() {
                        let s = next_val.into();
                        if !s.trim().is_empty() {
                            launcher_hotkey = s.trim().to_string();
                        }
                    }
                }
                "--lang" => {
                    if let Some(next_val) = it.next() {
                        let s = next_val.into();
                        if !s.trim().is_empty() {
                            lang = Some(s.trim().to_string());
                        }
                    }
                }
                "-h" | "--help" => show_help = true,
                "-V" | "--version" => show_version = true,
                "--list-tray" => list_tray = true,
                "--dump-diag" => dump_diag = true,
                "--restore" => restore_desktop = true,
                "--widget-dev" => widget_dev = true,
                "--widget-audit" => {
                    let rest: Vec<String> = it.by_ref().map(Into::into).collect();
                    widget_audit_args = Some(rest);
                    break;
                }
                _ => rune_args.push(arg),
            }
        }

        Self {
            hide_desktop_icons,
            keep_taskbar,
            no_appbar,
            no_wpn_takeover,
            no_tray_tap,
            launcher_hotkey,
            lang,
            debug_log,
            startup_metrics,
            benchmark_startup_ms,
            show_help,
            show_version,
            list_tray,
            dump_diag,
            restore_desktop,
            widget_dev,
            widget_audit_args,
            rune_args,
        }
    }

    /// Parses [`Self::launcher_hotkey`] into a Win32 [`HotkeySpec`].
    pub fn parsed_launcher_hotkey(&self) -> Win32Result<HotkeySpec> {
        parse_hotkey_spec(&self.launcher_hotkey)
    }

    /// Parses [`Self::lang`] (if provided) into a validated [`UiLocale`].
    pub fn parsed_locale(&self) -> Result<Option<UiLocale>, String> {
        match &self.lang {
            None => Ok(None),
            Some(raw) => UiLocale::from_code(raw).map(Some).ok_or_else(|| {
                format!(
                    "unsupported language '{raw}' (expected BCP 47 tag e.g. 'zh-CN', 'zh-TW', 'zh-HK', 'en-US')"
                )
            }),
        }
    }

    /// Returns `true` if Rune headless tooling mode is requested (e.g. `--snap`, `--tree`,
    /// `--list-windows`, `--list-tray`, `--desktop`, `--script`, etc.).
    ///
    /// In headless mode, `shell-app` MUST NOT hide the user's taskbar, register a system
    /// AppBar, or install global hotkeys.
    pub fn is_headless(&self) -> bool {
        self.list_tray
            || self.dump_diag
            || self.restore_desktop
            || self.widget_audit_args.is_some()
            || self.rune_args.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "--snap"
                    | "--tree"
                    | "--list-windows"
                    | "--list-scenes"
                    | "--script"
                    | "--trace"
                    | "--strip"
                    | "--video"
                    | "--html"
                    | "--desktop"
                    | "--out"
                    | "--first-pixels"
            ) || arg.starts_with("--snap=")
                || arg.starts_with("--tree=")
                || arg.starts_with("--desktop=")
                || arg.starts_with("--script=")
                || arg.starts_with("--trace=")
                || arg.starts_with("--strip=")
                || arg.starts_with("--video=")
                || arg.starts_with("--html=")
                || arg.starts_with("--out=")
        })
    }

    /// Returns `true` when `ExplorerGuard` should be engaged (live desktop mode with at least
    /// taskbar or desktop-icon hiding enabled).
    pub fn should_engage_explorer_guard(&self) -> bool {
        !self.is_headless() && (!self.keep_taskbar || self.hide_desktop_icons)
    }

    /// Returns `true` when the top `MenuBarAppBar` should be registered.
    pub fn should_register_appbar(&self) -> bool {
        !self.is_headless() && !self.no_appbar
    }

    /// Returns `true` when WPN notification takeover (native banner suppression, DataSink event
    /// stream, and desktop toast banner window) should be enabled.
    ///
    /// Strictly `false` in ALL headless modes (`--snap`, `--tree`, `--list-windows`, `--list-tray`,
    /// `--desktop`, `--script`, etc.) or when `--no-wpn-takeover` is explicitly passed.
    pub fn should_enable_wpn_takeover(&self) -> bool {
        !self.is_headless() && !self.no_wpn_takeover
    }

    /// Returns `true` when the read-only `tray_tap.dll` `Shell_TrayWnd` bypass should be enabled.
    ///
    /// Strictly `false` in ALL headless/diagnostic modes (`--snap`, `--tree`, `--list-windows`,
    /// `--list-tray`, `--desktop`, `--script`, `--trace`, `--strip`, `--video`, `--html`,
    /// `--first-pixels`, `-h`/`--help`, `-V`/`--version`) or when `--no-tray-tap` is passed.
    pub fn should_enable_tray_tap(&self) -> bool {
        !self.is_headless()
            && !self.no_tray_tap
            && !self.list_tray
            && !self.dump_diag
            && !self.restore_desktop
            && !self.show_help
            && !self.show_version
    }

    /// Returns `true` when Rune's `--desktop` virtual multi-window compositor mode is active.
    pub fn is_virtual_desktop(&self) -> bool {
        self.rune_args
            .iter()
            .any(|arg| arg == "--desktop" || arg.starts_with("--desktop="))
    }

    /// Returns the `--window <key>` target if explicitly specified on the command line.
    pub fn targeted_window(&self) -> Option<&str> {
        let mut iter = self.rune_args.iter();
        while let Some(arg) = iter.next() {
            if let Some(rest) = arg.strip_prefix("--window=") {
                return Some(rest);
            }
            if arg == "--window" {
                return iter.next().map(String::as_str);
            }
        }
        None
    }

    /// Returns the `--scene <name>` target if explicitly specified on the command line.
    pub fn targeted_scene(&self) -> Option<&str> {
        let mut iter = self.rune_args.iter();
        while let Some(arg) = iter.next() {
            if let Some(rest) = arg.strip_prefix("--scene=") {
                return Some(rest);
            }
            if arg == "--scene" {
                return iter.next().map(String::as_str);
            }
        }
        None
    }

    /// Parses an explicit `--size WxH` (or `--size=WxH`) logical size if present in `rune_args`.
    pub fn requested_size_dip(&self) -> Option<(f32, f32)> {
        let mut iter = self.rune_args.iter();
        while let Some(arg) = iter.next() {
            let val = if let Some(rest) = arg.strip_prefix("--size=") {
                Some(rest)
            } else if arg == "--size" {
                iter.next().map(String::as_str)
            } else {
                None
            };
            if let Some(spec) = val
                && let Some((w_str, h_str)) = spec.split_once(['x', 'X'])
                && let (Ok(w), Ok(h)) = (w_str.parse::<f32>(), h_str.parse::<f32>())
                && w > 0.0
                && h > 0.0
            {
                return Some((w, h));
            }
        }
        None
    }
}

/// Prints usage instructions to stdout.
pub fn print_help() {
    println!(
        "\
rune-mac-shell — macOS-inspired MenuBar, Liquid Glass Dock, Control Center & Spotlight for Windows 11

USAGE:
    shell-app [OPTIONS] [RUNE_TOOLING_FLAGS...]

OPTIONS:
    --hide-desktop-icons         Also hide desktop icons (SysListView32) while running
    --keep-taskbar               Keep the native Windows taskbar visible (safe side-by-side mode)
    --no-appbar                  Do not register top AppBar or alter primary monitor work area
    --no-wpn-takeover            Disable WPN toast takeover (restores any stale suppression marker)
    --no-tray-tap                Disable read-only tray_tap.dll bypass (use injection-free tray pipeline)
    --launcher-hotkey <SPEC>     Global hotkey to toggle Spotlight Search (default: Alt+Space)
    --lang <BCP47>               Set UI language (e.g. zh-CN, zh-TW, zh-HK, en-US; legacy zh/en accepted)
    --debug-log                  Enable verbose INFO diagnostic file logging in Release mode
    --startup-metrics            Print structured millisecond cold-start metrics to stdout
    --benchmark-startup[=MS]     Run live cold-start benchmark, print metrics after MS settle, and exit
    --restore                    Restore any hidden Explorer taskbars & orphaned top work-area gaps and exit
    -V, --version                Show version information and exit
    -h, --help                   Show this help message and exit

GLOBAL HOTKEYS:
    Alt + Space (default)        Toggle macOS-style Spotlight Search overlay
    Ctrl + Alt + Shift + Q       Emergency Escape — immediately restores Windows Explorer taskbar,
                                 desktop icons, and AppBar work area, then exits cleanly.

READ-ONLY DIAGNOSTICS (never hides the taskbar, registers AppBars, or alters the work area):
    --list-tray                 Dump every raw ToolbarWindow32 tray button (container, hwnd, pid,
                                exe/class, uid, fsState, dwState, hIcon, decoded pixel ratio, registry
                                IsPromoted) with its final Kept(Pinned|Collapsible) / Filtered(reason)
    --dump-diag                 Dump live monitors, work area, window ecology, settings, and recent
                                flight-recorder events and save %TEMP%\\rune-mac-shell-diag.txt

RUNE HEADLESS TOOLING FLAGS (forwarded automatically, never touches Explorer):
    --list-windows
    --window <menubar|dock|popover|spotlight> --snap <out.png> [--scene <name>] [--at <sec>]
                                 [--settle] [--size <WxH>] [--scale <N>] [--theme <dark|light>]
    --tree <tree.json>
    --desktop <backdrop.png> --snap <out.png>"
    );
}

#[cfg(test)]
mod tests {
    include!("cli/tests.rs");
}

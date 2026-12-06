# WindowsEx (`rune-mac-shell`)

[English](README.md) | [简体中文](README.zh-CN.md)

A macOS 27 Liquid Glass desktop shell overlay for Windows 11 (22H2–25H2), built with Rust, [Rune](https://github.com/anomalyco/rune), DirectComposition `HostBackdrop`, and `wgpu` (DirectX 12).

![WindowsEx Desktop Overview](docs/assets/shell-desktop-overview.png)
*Headless `shell-app` desktop showcase: top MenuBar with live tray integration, floating Liquid Glass Dock with Gaussian hover magnification, and Sequoia Bento Control Center.*

## Features

- **Liquid Glass MenuBar & Dock**: Top 28 DIP MenuBar with AppBar work-area reservation, system tray integration, and floating Bottom Dock with Gaussian icon magnification, spring animations, Smart Auto-Hide, fullscreen dodge, and drag-and-drop pinning/reordering.
- **Control Center & Popovers**: Sequoia-style Bento Control Center (volume, display brightness, Wi-Fi, Bluetooth, media playback controls via GSMTC, Do Not Disturb, CPU/memory metrics, and quick toggles) alongside frosted-glass menus, Window Fan, and Downloads Stack.
- **Spotlight & Apps Launcher**: Global `Alt + Space` Spotlight launcher with live app/window filtering and inline calculator evaluation, plus a full-grid Apps Launcher.
- **WPN Notification Takeover & Toast Banners**: Low-overhead Windows Push Notification (`WPN`) event sink and `wpndatabase.db` incremental reader with Liquid Glass floating banners and Notification Center integration.
- **Multi-Monitor & Per-Monitor DPI v2**: Independent MenuBar hosts, dynamic Dock monitor migration, mixed-DPI scaling, and negative-coordinate secondary display support.
- **Accessibility & Localization**: Supports Windows `Reduce Transparency` and `Reduce Motion` preferences, light/dark themes, and seamless Chinese (`zh-CN`) / English (`en-US`) switching.
- **Non-Destructive `ExplorerGuard`**: Safely hides and restores the native taskbar without ever killing `explorer.exe` or touching `Winlogon` registry entries.

## Showcase

All screenshots below are rendered directly by the project's headless `wgpu` pipeline (`shell-app` and `macos-kit-studio`).

### Desktop Shell (`shell-app`)

| Bento Control Center & Sub-Sheets | Adaptive Themes & Accessibility (`Reduce Transparency`) |
| :---: | :---: |
| ![Control Center and Floating Sheets](docs/assets/shell-control-center.png) | ![Dark, Light, and Reduce Transparency Comparison](docs/assets/shell-themes-accessibility.png) |
| **Main Panel · Bluetooth Sheet · Wi-Fi Password Drawer** — Single-pass Liquid Glass backdrop with depth-dimmed modal sheets, live hardware metrics, and bilingual switcher. | **Dark Liquid Glass · Light Liquid Glass · Reduce Transparency** — Automatic light/dark adaptation and crisp opaque matte fallback when Windows *Reduce Transparency* is enabled. |

### Design System & Optical Lab (`macos-kit-studio`)

| 1:1 Component Alignment & Live Refraction Strip | Real-Time Optical & Physics Lab (Snell Refraction) |
| :---: | :---: |
| ![macos-kit-studio Overview](docs/assets/studio-overview-dark.png) | ![macos-kit-studio Optical Lab](docs/assets/studio-optical-lab.png) |
| Pure declarative Rune `macos-kit` tokens & controls benchmarked 1:1 alongside an interactive 2-pass `wgpu` refraction testbed. | Interactive `Free Lens` specimen over 45° calibration stripes with 4× nearest-neighbor loupe, UV displacement readout, and 2D Snell ray cross-section. |

| Light Theme Overlays, Banners & Mini HUD | Bilingual Chrome, Glass Toolbar Islands & Sidebars |
| :---: | :---: |
| ![macos-kit-studio Light Overlays](docs/assets/studio-overlays-light.png) | ![macos-kit-studio Containers ZH](docs/assets/studio-containers-zh.png) |
| Context menus, 12-way conjoined popovers, alerts, floating toast banners, and Mini HUDs in light appearance. | Native-feeling window chrome, traffic lights, discrete circular glass toolbar islands, and scrollable sidebars with soft edge feathering (`zh-CN` / `en-US`). |

Try the interactive workbench or capture headless snapshots yourself:

```powershell
# Launch the interactive macos-kit-studio workbench
cargo run --release -p macos-kit-studio

# Or render a headless Optical Lab PNG without opening a window
cargo run --release -p macos-kit-studio -- --page motion-lab --dark --lab-backdrop rainbow --lab-specimen free-lens --lab-lock 1.0 --window-size 1440x900 --scale 1.25 --snap optical-lab.png
```

## Workspace Architecture

All Rust crates live under `rune-mac-shell/crates/`:

| Crate | Responsibility |
|---|---|
| `shell-app` | Main binary (`shell-app.exe`), multi-window event loop, OS services hub (audio, brightness, Wi-Fi, Bluetooth, WPN, capture), and CLI |
| `shell-ui` | Pure declarative Rune UI (`#![forbid(unsafe_code)]`, zero `windows*` dependencies), tokens, motion springs, and localization |
| `shell-compositor` | DirectComposition `HostBackdrop` squircle glass, `WM_NCHITTEST` click-through, and overlay window styling |
| `shell-win32` | Win32 `ExplorerGuard`, AppBar work-area reservation, window tracking, tray proxy/state fusion, and High-DPI icon extraction |
| `macos-kit` | macOS 27 design-system tokens and reusable Rune UI components |
| `macos-optical` | Liquid Glass, Progressive Blur, Conic Wheel, Squircle Icon, and Analytic Dot shaders (`WGSL` + precompiled `DXBC`) |
| `tray-tap-dll` | Minimal single-thread read-only `Shell_TrayWnd` tap DLL (`tray_tap.dll`) |
| `macos-kit-studio` | Component showcase and optical bench inspection tool (`publish = false`) |

## Requirements

- **OS**: Windows 11 x64 (22H2–25H2) with a DirectX 12 compatible GPU
- **Toolchain**:
  - [Rust](https://rustup.rs/) stable toolchain (Edition 2024, Rust 1.85+)
  - Visual Studio Build Tools with **Desktop development with C++** (MSVC) and Windows 11 SDK
  - Git with submodule support

## Building from Source

Clone the repository **including submodules**:

```powershell
git clone --recursive https://github.com/GrenAnHao/WindowsEx.git
cd WindowsEx\rune-mac-shell
```

If you already cloned without `--recursive`:

```powershell
git submodule update --init --recursive
```

Build **both** `shell-app` and `tray-tap-dll` in Release mode so `tray_tap.dll` sits next to `shell-app.exe`:

```powershell
cargo build --release -p shell-app -p tray-tap-dll
```

Output binaries:
- `rune-mac-shell\target\release\shell-app.exe`
- `rune-mac-shell\target\release\tray_tap.dll`

> **Important:** `shell-app.exe` only loads `tray_tap.dll` from the exact same directory as the executable (to prevent DLL search-order hijacking). If `tray_tap.dll` is missing, `shell-app.exe` still runs normally using its injection-free tray fallback pipeline.

## Usage & CLI Options

Run `shell-app.exe` directly or pass options from a terminal:

```text
shell-app [OPTIONS]
```

| Option | Description |
|---|---|
| `--keep-taskbar` | Keep the native Windows taskbar visible (safe side-by-side testing mode) |
| `--no-appbar` | Do not register top AppBar or alter primary monitor work area |
| `--no-tray-tap` | Disable read-only `tray_tap.dll` bypass and use the injection-free tray pipeline |
| `--no-wpn-takeover` | Disable WPN toast takeover (restores any stale suppression marker) |
| `--hide-desktop-icons` | Also hide desktop icons (`SysListView32`) while running |
| `--launcher-hotkey <SPEC>` | Override global Spotlight hotkey (default: `Alt+Space`) |
| `--lang <zh\|en>` | Set UI language (`%APPDATA%\rune-mac-shell\settings.json`) |
| `--list-tray` | Read-only tray diagnostic dump (does not hide taskbar or modify work area) |
| `--debug-log` | Enable verbose `INFO` diagnostic logging to `%TEMP%\rune-mac-shell.log` |
| `--startup-metrics` | Print cold-start timing milestones to stdout |
| `--benchmark-startup[=MS]` | Run bounded startup benchmark and exit cleanly |
| `-V`, `--version` | Show version information |
| `-h`, `--help` | Show CLI help and exit |

**Global Hotkeys:**
- `Alt + Space` (default): Toggle Spotlight Search
- `Ctrl + Alt + Shift + Q`: Emergency escape — immediately restores the Windows taskbar, desktop icons, AppBar work area, and WPN state, then exits cleanly

## Safety & Antivirus Notice

- **Zero Explorer Termination / Zero Registry Shell Hijack**: `ExplorerGuard` never terminates `explorer.exe` and never modifies `Winlogon` registry keys. Normal exit, `Ctrl + Alt + Shift + Q`, or crash-recovery guards restore the taskbar and native Windows notification settings automatically.
- **About `tray_tap.dll` and Antivirus False Positives**: `tray_tap.dll` uses a single-thread, strictly read-only `WH_GETMESSAGE` + `SetWindowSubclass` listener on `Shell_TrayWnd` to observe real-time tray icon updates and balloons without blocking Explorer. Because `SetWindowsHookExW` across processes can trigger heuristic alerts in some security suites, `shell-app.exe` supports `--no-tray-tap` to run completely without DLL loading.

## Configuration & Log Paths

- Settings & persistent state: `%APPDATA%\rune-mac-shell\` (`settings.json`, `motion_config.json`, `tray_layout.json`, `notifications_dismissed.json`, `wpn_suppress.json`)
- Diagnostic logs: `%TEMP%\rune-mac-shell.log` (with `--debug-log`) and `%TEMP%\rune-mac-shell-freeze.log`

## Acknowledgements

- Powered by [Rune](https://github.com/anomalyco/rune) (`anomalyco/rune`, MIT License).

## License & Disclaimer

Licensed under the [MIT License](LICENSE).

**Disclaimer:** WindowsEx is an independent open-source project and is not affiliated with, endorsed by, or sponsored by Apple Inc. or Microsoft Corporation. "macOS", "Liquid Glass", and "Windows" are trademarks of their respective owners.

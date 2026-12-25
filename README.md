<div align="center">
  <img src="docs/assets/windowsex-icon.svg" width="96" height="96" alt="WindowsEx Logo" />
  <h1>WindowsEx (<code>rune-mac-shell</code>)</h1>
  <p><a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a></p>
  <p>A macOS 27 Liquid Glass desktop shell overlay for Windows 11 (22H2–25H2), built with Rust, <a href="https://github.com/anomalyco/rune">Rune</a>, DirectComposition <code>HostBackdrop</code>, and <code>wgpu</code> (DirectX 12).</p>
</div>

![WindowsEx Promotional Poster](docs/assets/windowsex-poster.png)
*WindowsEx (`rune-mac-shell`): Liquid Glass desktop shell overlay, Sequoia Bento Control Center, 11 built-in sandboxed widgets, and hardware-accelerated optical refraction engine.*

## Quick Download & Install (No Compilation Required)

Runs directly on **Windows 11 x64 (22H2–25H2)** with a DirectX 12 GPU — no Rust toolchain or installer needed:

| Download Option | Direct One-Click Download | How to Run |
|---|---|---|
| **Full Portable Bundle** | [Download `WindowsEx-win64.zip`](https://github.com/GrenAnHao/WindowsEx/releases/latest/download/WindowsEx-win64.zip) | Extract anywhere and double-click **`WindowsEx.exe`** (ships with sibling `tray_tap.dll` alongside README/license docs) |
| **Standalone Single-File EXE (Recommended)** | [Download `WindowsEx-win64.exe`](https://github.com/GrenAnHao/WindowsEx/releases/latest/download/WindowsEx-win64.exe) | Download and double-click directly (embeds `tray_tap.dll` inside the EXE and extracts it on demand to `%LOCALAPPDATA%\rune-mac-shell\bin\`; pass `--no-tray-tap` to disable) |
| **All Versions & Changelog** | [GitHub Releases](https://github.com/GrenAnHao/WindowsEx/releases) · [Changelog](CHANGELOG.md) | Pick a specific release tag (`WindowsEx-vX.Y.Z-win64.*`), view release notes, or verify `SHA256SUMS.txt` |

**Quick Start Tips:**
- **Want to test safely side-by-side first?** Open PowerShell in the folder and run `.\WindowsEx.exe --keep-taskbar` (or `.\WindowsEx-win64.exe --keep-taskbar`) so your native Windows taskbar remains visible.
- **Instant Exit / Restore:** Press **`Ctrl + Alt + Shift + Q`** at any time to immediately restore your stock Windows taskbar, desktop icons, and notifications (`explorer.exe` is never killed or modified).
- **Windows SmartScreen notice?** If Windows shows *"Windows protected your PC"* on an unsigned open-source binary, click **More info** -> **Run anyway**.

## Features

- **100% Apple Design Spec Fidelity**: Benchmarked strictly against the [macOS 27 Design Baseline](docs/macos27-audit) and typed Liquid Glass optical contracts ([`macos-optical/src/spec.rs`](rune-mac-shell/crates/macos-optical/src/spec.rs), [`glass_spec.rs`](rune-mac-shell/crates/macos-kit/src/materials/glass_spec.rs)) — `Clear` / `Regular` / `Spotlight` material tiers, `-135°` top specular rims, concentric squircles, Frame-0 pre-compositing, and single-pass blur (zero glass-on-glass muddiness).
- **Pure Rust & GPU Hardware Acceleration**: Pure declarative `shell-ui` (`#![forbid(unsafe_code)]`), interruptible critically-damped physical springs at 60fps, DirectComposition `HostBackdrop` compositing, and `wgpu` (DirectX 12) `WGSL` + precompiled `DXBC` optical shaders.
- **Liquid Glass MenuBar & Dock**: Top 28 DIP MenuBar with AppBar work-area reservation, live system tray & workspace/window menus, and floating Bottom Dock with Gaussian icon magnification, Genie minimize/restore animations, live window preview stack, Smart Auto-Hide, fullscreen dodge, and drag-and-drop pinning/reordering.
- **Control Center & Popovers**: Sequoia-style Bento Control Center (volume, display brightness, Wi-Fi, Wired/TUN adapter status drawer, Bluetooth, GSMTC media playback, Do Not Disturb, Stage Manager, CPU/memory metrics, `简 | 台 | 港 | EN` switcher) alongside frosted-glass menus, Window Fan, and Downloads Stack.
- **Spotlight & Apps Launcher**: Global `Alt + Space` Spotlight launcher with live app/window filtering and inline calculator evaluation, plus a full-grid Apps Launcher (Launchpad).
- **WPN Notification Takeover & Toast Banners**: Low-overhead Windows Push Notification (`WPN`) event sink and `wpndatabase.db` incremental reader with Liquid Glass floating banners and grouped Notification Center integration.
- **Multi-Monitor & Per-Monitor DPI v2**: Independent MenuBar hosts, dynamic Dock monitor migration, mixed-DPI scaling, and negative-coordinate secondary display support.
- **Desktop Widgets System & 11 Built-in Sandboxed Widgets (`v0.1.9`)**: Powered by pure-Rust `rune-script 0.14` sandboxing and declarative IR (`shell-widget-ir` / `shell-widgets`), shipping 11 built-in `.rn` widgets (Clock, Weather w/ Open-Meteo, Batteries, Reminders, System Telemetry, Pomodoro, Desk Hub, Stocks, Photos, Shortcuts, Notes) with multi-monitor desktop surfaces, Smart Stacks, Gallery, per-widget Settings, Notification Center Accessory widgets, and `Auto` / `FullColor` / `Vibrant` / `Clear` / `Tinted` appearance modes.
- **Accessibility & Localization**: Supports Windows `Reduce Transparency` and `Reduce Motion` preferences, light/dark themes, Windows MUI preferred language negotiation, and seamless switching across Simplified Chinese (`zh-CN`), Traditional Chinese (`zh-TW` / `zh-HK`), and English (`en-US`).
- **Non-Destructive `ExplorerGuard` & Screenshot Overlay Yield**: Safely hides and restores the native taskbar without killing `explorer.exe`, ships with compile-time embedded `tray_tap.dll` single-file EXE extraction, and cleanly yields overlays during fullscreen WeChat/QQ/Snipaste/Snipping Tool captures.

## Showcase

### Live Windows 11 Desktop (`2K` Real-Machine Captures)

Real-machine screenshots and recordings captured directly on Windows 11 (`2560×1440` display):

![WindowsEx Live 2K Desktop](docs/assets/live/desktop-2k-clean-overview.png)
*Live Windows 11 desktop running `WindowsEx`: adaptive transparent top MenuBar with live tray integration, hidden native taskbar/icons via `ExplorerGuard`, and floating Liquid Glass Dock.*

| Genie Window Minimize & Restore | Dock Gaussian Sweep · Launchpad · Spotlight (`Alt+Space`) |
| :---: | :---: |
| ![Live Genie Minimize](docs/assets/live/live-genie-minimize.gif) | ![Live Launchpad and Spotlight](docs/assets/live/live-dock-launchpad-spotlight.gif) |
| **Genie / Magic-Lamp Animation** — Smooth hardware-accelerated window funnel minimize and restore directly into the Dock. | **Gaussian Dock → Launchpad → Spotlight** — Responsive spring magnification, frosted Apps Launcher pagination, and instant global search. |

| Dock Window Preview Stack & Gaussian Tooltip | MenuBar Workspace Dropdown |
| :---: | :---: |
| ![Dock Window Preview Stack](docs/assets/live/dock-window-preview-stack.png)<br>![Dock Gaussian Tooltip](docs/assets/live/dock-gaussian-hover-tooltip.png) | ![MenuBar Workspace Dropdown](docs/assets/live/menubar-workspace-dropdown.png) |
| Multi-window thumbnail preview stack with minimized badges and Gaussian hover magnification pill. | Native-feeling top MenuBar `Workspace` menu (`Alt+Space` Spotlight, Dock auto-hide, instant `English` switch, Task Manager). |

| Live Control Center & Wired / TUN Drawer | WPN Grouped Notification Center & Toast |
| :---: | :---: |
| <img src="docs/assets/live/control-center-full-panel.png" width="48%" alt="Live Control Center" /> <img src="docs/assets/live/control-center-ethernet-tun-drawer.png" width="48%" alt="Live Ethernet TUN Drawer" /> | <img src="docs/assets/live/notification-center-grouped.png" width="52%" alt="Live Notification Center" /><br><img src="docs/assets/live/notification-toast-banner.png" width="68%" alt="Live Notification Toast" /> |
| Live hardware brightness/volume sliders, `zh-CN \| EN` toggle, CPU/RAM meters, and Wired NIC / `TUN` proxy status drawer. | Real-time Windows Push Notification (`WPN`) takeover with grouped app cards and floating Liquid Glass toast banners. |

### Headless `wgpu` Renders (`shell-app` & `macos-kit-studio`)

The screenshots below are rendered deterministically by the project's headless `wgpu` pipeline (`shell-app` and `macos-kit-studio`).

### Desktop Shell (`shell-app`)

![WindowsEx Desktop Overview](docs/assets/shell-desktop-overview.png)
*Headless `shell-app` desktop showcase: top MenuBar with live tray integration, floating Liquid Glass Dock with Gaussian hover magnification, and Sequoia Bento Control Center.*

| Bento Control Center & Sub-Sheets | Adaptive Themes & Accessibility (`Reduce Transparency`) |
| :---: | :---: |
| ![Control Center and Floating Sheets](docs/assets/shell-control-center.png) | ![Dark, Light, and Reduce Transparency Comparison](docs/assets/shell-themes-accessibility.png) |
| **Main Panel · Bluetooth Sheet · Wi-Fi Password Drawer** — Single-pass Liquid Glass backdrop with depth-dimmed modal sheets, live hardware metrics, and bilingual switcher. | **Dark Liquid Glass · Light Liquid Glass · Reduce Transparency** — Automatic light/dark adaptation and crisp opaque matte fallback when Windows *Reduce Transparency* is enabled. |

### Desktop Widgets & Stage Manager (`v0.1.9` Headless Renders & Full-Desktop Demo)

- **Headless Full-Desktop Walkthrough (`2560×1440 @ 60fps` via Rune `--desktop`)**: [windowsex-v0.1.5-desktop-demo.mp4](docs/assets/live/windowsex-v0.1.5-desktop-demo.mp4) — Demonstrates Smart Stack scroll flipping, Stack Editor, Widget Gallery quick-add, Liquid Glass `Clear` appearance transition, Notification Center Accessory widgets & AOD toggle, Control Center `EN`/`zh-CN` switching, and Dock Gaussian magnification.

![Headless Full Desktop with Widgets](docs/assets/widgets-desktop-overview.png)
*Headless `--desktop` composite featuring MenuBar `Widgets` dropdown, 4 default Desktop Widgets / Smart Stack, and floating Bottom Dock.*

| 11 Built-in Sandboxed Widgets Showcase | Dark / Light / Reduce Transparency Comparison |
| :---: | :---: |
| ![11 Built-in Widgets Showcase](docs/assets/widgets-builtins-showcase.png) | ![Desktop Widgets Dark](docs/assets/widgets-desktop-dark.png)<br>![Desktop Widgets Light](docs/assets/widgets-desktop-light.png) ![Desktop Widgets Reduce Transparency](docs/assets/widgets-desktop-rt.png) |
| Clock, Weather, Batteries, Reminders, System Pulse, Focus Pomodoro, Desk Hub, Stocks, Photos, Shortcuts, and Notes running under strict `rune-script` budgets. | Automatic dark Liquid Glass, light frosted glass, and Windows *Reduce Transparency* matte fallback. |

| Widget Gallery (`780×540`) & Stack Editor | Settings · Notification Center Accessory · Stage Manager |
| :---: | :---: |
| <img src="docs/assets/widgets-gallery-dark.png" width="60%" alt="Widget Gallery" /> <img src="docs/assets/widgets-stack-editor-dark.png" width="36%" alt="Stack Editor" /> | <img src="docs/assets/widgets-settings-dark.png" width="34%" alt="Widget Settings" /> <img src="docs/assets/widgets-nc-dark.png" width="31%" alt="Notification Center Widgets" /> <img src="docs/assets/stage-manager-cc-dark.png" width="31%" alt="Stage Manager Control Center" /> |
| Categorized & size-filtered Widget Gallery with drag-to-desktop or click `+` mounting alongside the Smart Stack Carousel Editor. | Open-Meteo city search / photo picker settings, Notification Center top 4 `AccRect` Accessory widgets (with AOD toggle), and Stage Manager Control Center sheet. |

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
| `shell-widget-ir` | Pure declarative desktop widget IR schema, layout grid types, appearance modes, callback tokens, and tree audit helpers |
| `shell-widgets` | Sandboxed `rune-script 0.14` widget runtime, 11 built-in `.rn` scripts, atomic KV store, and SWR Open-Meteo network service |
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

Building `shell-app` automatically compiles and embeds `tray_tap.dll` inside `shell-app.exe` (you can also pass `tray-tap-dll` explicitly if you want a separate copy next to the executable):

```powershell
cargo build --release -p shell-app
```

Output binary:
- `rune-mac-shell\target\release\shell-app.exe` (single-file executable with `tray_tap.dll` embedded)

> **Important:** For DLL search-order security, `shell-app.exe` only loads a sibling `tray_tap.dll` next to the executable first; if none is present, it materializes the embedded DLL into `%LOCALAPPDATA%\rune-mac-shell\bin\` (never searching CWD, `%TEMP%`, or `PATH`). Pass `--no-tray-tap` to run completely without DLL extraction or loading via the injection-free tray fallback pipeline.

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
- Embedded DLL cache (when running standalone EXE without sibling `tray_tap.dll`): `%LOCALAPPDATA%\rune-mac-shell\bin\`
- Diagnostic logs: `%TEMP%\rune-mac-shell.log` (with `--debug-log`) and `%TEMP%\rune-mac-shell-freeze.log`

## Acknowledgements

- Powered by [Rune](https://github.com/anomalyco/rune) (`anomalyco/rune`, MIT License).

## License & Disclaimer

Licensed under the [MIT License](LICENSE).

**Disclaimer:** WindowsEx is an independent open-source project and is not affiliated with, endorsed by, or sponsored by Apple Inc. or Microsoft Corporation. "macOS", "Liquid Glass", and "Windows" are trademarks of their respective owners.

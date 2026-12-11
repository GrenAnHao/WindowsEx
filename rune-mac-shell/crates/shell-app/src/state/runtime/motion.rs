//! MotionConfig persistence/hot-reload, settings reload, accessibility animation/transparency
//! synchronization, Do Not Disturb, Option/Alt modifier sync, and popover HWND flags.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use shell_ui::MotionConfig;
use shell_win32::{DirChangeWatcher, decode_settings_json};

use super::types::ShellRuntime;

/// Returns the default persistent path `%APPDATA%\rune-mac-shell\motion_config.json`.
pub fn default_motion_config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(|appdata| PathBuf::from(appdata).join("rune-mac-shell").join("motion_config.json"))
}

/// Loads [`MotionConfig`] from `path` if it exists; when absent and `write_if_missing` is `true`,
/// creates parent directories and writes default JSON cleanly.
pub fn load_or_init_motion_config_at(
    path: Option<&Path>,
    write_if_missing: bool,
) -> (MotionConfig, Option<SystemTime>) {
    let Some(p) = path else {
        return (MotionConfig::default(), None);
    };
    match fs::read_to_string(p) {
        Ok(raw) => {
            let mtime = fs::metadata(p).ok().and_then(|m| m.modified().ok());
            match MotionConfig::load_from_json_str(&raw) {
                Ok(cfg) => (cfg, mtime),
                Err(err) => {
                    eprintln!(
                        "[shell-app] invalid motion_config.json ({}): {err}; using defaults",
                        p.display()
                    );
                    (MotionConfig::default(), mtime)
                }
            }
        }
        Err(_) => {
            let cfg = MotionConfig::default();
            if write_if_missing {
                let mtime = persist_motion_config_at(Some(p), &cfg);
                return (cfg, mtime);
            }
            (cfg, None)
        }
    }
}

/// Writes `cfg` to `path` cleanly and returns the resulting file mtime (if readable).
pub fn persist_motion_config_at(path: Option<&Path>, cfg: &MotionConfig) -> Option<SystemTime> {
    let p = path?;
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match cfg.to_json_string_pretty() {
        Ok(json) => {
            if let Err(err) = fs::write(p, json) {
                eprintln!("[shell-app] write motion_config.json failed ({}): {err}", p.display());
            }
        }
        Err(err) => eprintln!("[shell-app] serialize MotionConfig failed: {err}"),
    }
    fs::metadata(p).ok().and_then(|m| m.modified().ok())
}

/// Pure predicate determining whether window minimize/restore animations are disabled.
///
/// Returns `true` whenever **any** of the following conditions holds:
/// 1. Shell-side configuration disabled window animations (`!genie_enabled`,
///    `reduce_motion_override == Some(true)`, or `effective_reduce_motion`),
/// 2. Windows `SPI_GETCLIENTAREAANIMATION` is `false` (`!os_client_area_animation`),
/// 3. Windows `SPI_GETANIMATION` has `ANIMATIONINFO.iMinAnimate == 0` (`!os_min_animate`).
#[inline]
pub const fn compute_window_animations_disabled(
    genie_enabled: bool,
    reduce_motion_override: Option<bool>,
    effective_reduce_motion: bool,
    os_client_area_animation: bool,
    os_min_animate: bool,
) -> bool {
    !genie_enabled
        || matches!(reduce_motion_override, Some(true))
        || effective_reduce_motion
        || !os_client_area_animation
        || !os_min_animate
}

impl ShellRuntime {
    /// Returns a cloned snapshot of the active 3-tier [`MotionConfig`].
    pub fn current_motion_config(&self) -> MotionConfig {
        self.motion_state
            .motion_config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns the live effective `Reduce Motion` state (`reduce_motion_override` merged over OS).
    #[inline]
    pub fn effective_reduce_motion(&self) -> bool {
        self.motion_state
            .effective_reduce_motion
            .load(Ordering::Acquire)
    }

    /// Returns the live OS `Reduce Transparency` state (Windows Transparency Effects Off or High Contrast).
    #[inline]
    pub fn effective_reduce_transparency(&self) -> bool {
        self.motion_state
            .os_reduce_transparency
            .load(Ordering::Acquire)
    }

    /// Returns the live `Do Not Disturb` toggle state.
    #[inline]
    pub fn is_do_not_disturb(&self) -> bool {
        self.do_not_disturb.load(Ordering::Acquire)
    }

    /// Sets `Do Not Disturb` and synchronizes `MenuBarState` (all displays) + Control Center if open.
    pub fn set_do_not_disturb(&self, enabled: bool) {
        self.do_not_disturb.store(enabled, Ordering::Release);
        self.broadcast_to_all_menubars_if(move |state| {
            if state.do_not_disturb != enabled {
                state.do_not_disturb = enabled;
                true
            } else {
                false
            }
        });
        self.popover_handle.update_if(move |state, _| {
            if let shell_ui::PopoverContent::ControlCenter(ref mut cc) = state.content
                && cc.do_not_disturb != enabled
            {
                cc.do_not_disturb = enabled;
                return true;
            }
            false
        });
    }

    /// Flips `Do Not Disturb` and returns the new value.
    pub fn toggle_do_not_disturb(&self) -> bool {
        let next = !self.is_do_not_disturb();
        self.set_do_not_disturb(next);
        next
    }

    /// Synchronizes live `Option/Alt` modifier state into `MenuBarState` (all displays),
    /// `DockState`, and `PopoverState`.
    pub fn set_option_alt_held(&self, held: bool) {
        let prev = self.option_alt_held.swap(held, Ordering::AcqRel);
        if prev == held {
            return;
        }
        self.broadcast_to_all_menubars_if(move |state| {
            if state.option_alt_held != held {
                state.option_alt_held = held;
                true
            } else {
                false
            }
        });
        self.dock_handle.update_if(move |state, _| {
            if state.option_alt_held != held {
                state.option_alt_held = held;
                true
            } else {
                false
            }
        });
        self.popover_handle.update_if(move |state, _| {
            if state.option_alt_held != held {
                state.set_option_alt_held(held);
                true
            } else {
                false
            }
        });
    }

    #[inline]
    pub fn is_option_alt_held(&self) -> bool {
        self.option_alt_held.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_popover_hwnd(&self, hwnd: isize) {
        self.popover_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
        self.sync_stage_manager_anchors();
    }

    #[inline]
    pub fn popover_hwnd(&self) -> isize {
        self.popover_hwnd.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_volume_hud_hwnd(&self, hwnd: isize) {
        self.volume_hud_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
    }

    #[inline]
    pub fn volume_hud_hwnd(&self) -> isize {
        self.volume_hud_hwnd.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_spotlight_hwnd(&self, hwnd: isize) {
        self.core_flags.spotlight_hwnd.store(hwnd, Ordering::Release);
    }

    #[inline]
    pub fn spotlight_hwnd(&self) -> isize {
        self.core_flags.spotlight_hwnd.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_toast_banner_hwnd(&self, hwnd: isize) {
        self.core_flags.toast_banner_hwnd.store(hwnd, Ordering::Release);
    }

    #[inline]
    pub fn toast_banner_hwnd(&self) -> isize {
        self.core_flags.toast_banner_hwnd.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_apps_launcher_hwnd(&self, hwnd: isize) {
        self.core_flags.apps_launcher_hwnd.store(hwnd, Ordering::Release);
    }

    #[inline]
    pub fn apps_launcher_hwnd(&self) -> isize {
        self.core_flags.apps_launcher_hwnd.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_screenshot_yield_active(&self, active: bool) {
        self.core_flags
            .screenshot_yield_active
            .store(active, Ordering::Release);
    }

    #[inline]
    pub fn is_screenshot_yield_active(&self) -> bool {
        self.core_flags.screenshot_yield_active.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_menubar_popover_open(&self, open: bool) {
        self.menubar_popover_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_menubar_popover_open(&self) -> bool {
        self.menubar_popover_open.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_cc_floating_sheet_open(&self, open: bool) {
        self.core_flags.cc_floating_sheet_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_cc_floating_sheet_open(&self) -> bool {
        self.core_flags.cc_floating_sheet_open.load(Ordering::Acquire)
    }

    pub fn set_dismiss_popovers_callback(&self, cb: crate::state::runtime::types::SurfaceWakeFn) {
        if let Ok(mut slot) = self.core_callbacks.dismiss_popovers_cb.lock() {
            *slot = Some(cb);
        }
    }

    pub fn dismiss_open_popovers(&self) {
        if !self.is_popover_open() {
            return;
        }
        let cb = self
            .core_callbacks
            .dismiss_popovers_cb
            .lock()
            .ok()
            .and_then(|g| g.clone());
        if let Some(cb) = cb {
            cb();
        }
    }

    /// Pushes a new [`MotionConfig`] to `ShellRuntime`, `DockState`, `MenuBarState`, and `PopoverState`.
    pub fn apply_motion_config(&self, cfg: MotionConfig) {
        let os_rm = self.motion_state.os_reduce_motion.load(Ordering::Acquire);
        let effective_rm = cfg.resolve_effective_reduce_motion(os_rm);
        {
            let mut guard = self
                .motion_state
                .motion_config
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = cfg.clone();
        }
        self.motion_state
            .effective_reduce_motion
            .store(effective_rm, Ordering::Release);
        self.recompute_window_animations_disabled();
        self.push_motion_into_windows(cfg, effective_rm);
    }

    /// Updates cached OS `SPI_GETCLIENTAREAANIMATION` (`os_reduce_motion = !enabled`) and
    /// `SPI_GETANIMATION` (`os_min_animate = iMinAnimate != 0`) preferences (`WM_SETTINGCHANGE`,
    /// zero polling), refreshing `are_window_animations_disabled()` and propagating effective
    /// `Reduce Motion` when not overridden.
    pub fn sync_os_animation_settings(&self, os_reduce_motion: bool, os_min_animate: bool) {
        self.motion_state
            .os_reduce_motion
            .store(os_reduce_motion, Ordering::Release);
        self.motion_state
            .os_min_animate
            .store(os_min_animate, Ordering::Release);
        let cfg = self.current_motion_config();
        let effective_rm = cfg.resolve_effective_reduce_motion(os_reduce_motion);
        let prev = self
            .motion_state
            .effective_reduce_motion
            .swap(effective_rm, Ordering::AcqRel);
        self.recompute_window_animations_disabled();
        if prev != effective_rm {
            self.push_motion_into_windows(cfg, effective_rm);
        }
    }

    /// Updates the cached OS `SPI_GETCLIENTAREAANIMATION` preference (`WM_SETTINGCHANGE`) and
    /// propagates effective `Reduce Motion` when not overridden.
    #[allow(dead_code)]
    pub fn sync_os_reduce_motion(&self, os_reduce_motion: bool) {
        let os_min_animate = self.motion_state.os_min_animate.load(Ordering::Acquire);
        self.sync_os_animation_settings(os_reduce_motion, os_min_animate);
    }

    /// Updates cached OS `Reduce Transparency` state (`WM_SETTINGCHANGE`) and propagates to all
    /// live shell surfaces (singleton Dock, primary & secondary MenuBars, Popover, Spotlight, Apps Launcher).
    pub fn sync_os_reduce_transparency(&self, reduce_transparency: bool) {
        let prev = self
            .motion_state
            .os_reduce_transparency
            .swap(reduce_transparency, Ordering::AcqRel);
        if prev == reduce_transparency {
            return;
        }
        self.dock_handle.update(move |state, _| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.update_apps_launcher(move |state| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.broadcast_to_all_menubars(move |state| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.popover_handle.update(move |state, _| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.spotlight_handle.update(move |state, _| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.update_toast_banner(move |state| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.wake_dock_surface();
    }

    /// Toggles `Reduce Motion` via Control Center Bento tile (`reduce_motion_override = Some(next)`),
    /// persists to `motion_config.json` (in live mode), and returns the new effective state.
    pub fn toggle_reduce_motion_override(&self) -> bool {
        let next = !self.effective_reduce_motion();
        let mut cfg = self.current_motion_config();
        cfg.reduce_motion_override = Some(next);
        if !self.is_headless {
            let path = default_motion_config_path();
            let mtime = persist_motion_config_at(path.as_deref(), &cfg);
            if let Ok(mut guard) = self.motion_state.motion_config_mtime.lock() {
                *guard = mtime;
            }
            // Drain self-write notification so the next idle check stays zero-I/O.
            if let Ok(mut wguard) = self.motion_state.motion_config_watcher.lock()
                && let Some(ref mut watcher) = *wguard
            {
                let _ = watcher.take_changed();
            }
        }
        self.apply_motion_config(cfg);
        next
    }

    /// Checks `%APPDATA%\rune-mac-shell\{motion_config.json, settings.json}` via a single zero-I/O
    /// Win32 directory notification handle (`FindFirstChangeNotificationW`) and hot-reloads any
    /// externally edited motion or Dock settings without idle filesystem polling.
    pub fn poll_motion_config_reload(&self) -> bool {
        if self.is_headless {
            return false;
        }
        let Some(motion_path) = default_motion_config_path() else {
            return false;
        };
        if !self
            .motion_state
            .motion_config_watcher_inited
            .swap(true, Ordering::AcqRel)
            && let Some(dir) = motion_path.parent()
            && let Some(watcher) = DirChangeWatcher::new(dir)
            && let Ok(mut guard) = self.motion_state.motion_config_watcher.lock()
        {
            *guard = Some(watcher);
        }
        if let Ok(mut guard) = self.motion_state.motion_config_watcher.lock()
            && let Some(ref mut watcher) = *guard
            && !watcher.take_changed()
        {
            return false;
        }
        let motion_reloaded = self.poll_motion_config_reload_from(&motion_path);
        let settings_path = self
            .settings_store
            .lock()
            .ok()
            .map(|s| s.path().to_path_buf());
        let settings_reloaded = settings_path
            .as_deref()
            .is_some_and(|p| self.poll_settings_reload_from(p));
        motion_reloaded || settings_reloaded
    }

    /// Hot-reloads `settings.json` from `path` when its mtime changes, applying updated v4 Dock
    /// preferences (`show_recents`, `downloads_stack`, `downloads_folder`, `icon_tiles`,
    /// `dock_icon_size_dip`, `dock_magnify_percent`, `dock_auto_hide`) immediately.
    pub fn poll_settings_reload_from(&self, path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        let changed = {
            let guard = self
                .motion_state
                .settings_file_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.is_none_or(|prev| prev != mtime)
        };
        if !changed {
            return false;
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return false;
        };
        let Ok(decoded) = decode_settings_json(&raw) else {
            return false;
        };
        let normalized = decoded.normalized();
        {
            let mut guard = self
                .motion_state
                .settings_file_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(mtime);
        }
        if let Ok(mut store) = self.settings_store.lock() {
            *store.settings_mut() = normalized.clone();
        }
        self.apply_live_dock_settings_from_struct(&normalized);
        true
    }

    pub(in crate::state) fn record_self_settings_write(&self) {
        if self.is_headless {
            return;
        }
        if let Ok(store) = self.settings_store.lock()
            && let Ok(meta) = fs::metadata(store.path())
            && let Ok(mtime) = meta.modified()
            && let Ok(mut guard) = self.motion_state.settings_file_mtime.lock()
        {
            *guard = Some(mtime);
        }
        if let Ok(mut wguard) = self.motion_state.motion_config_watcher.lock()
            && let Some(ref mut watcher) = *wguard
        {
            let _ = watcher.take_changed();
        }
    }

    pub fn poll_motion_config_reload_from(&self, path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        let changed = {
            let guard = self
                .motion_state
                .motion_config_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.is_none_or(|prev| prev != mtime)
        };
        if !changed {
            return false;
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return false;
        };
        let Ok(cfg) = MotionConfig::load_from_json_str(&raw) else {
            return false;
        };
        {
            let mut guard = self
                .motion_state
                .motion_config_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(mtime);
        }
        self.apply_motion_config(cfg);
        true
    }

    fn push_motion_into_windows(&self, cfg: MotionConfig, effective_rm: bool) {
        let cfg_dock = cfg.clone();
        self.dock_handle.update(move |state, _| {
            state.set_motion_config(cfg_dock);
            state.set_reduce_motion(effective_rm);
        });
        let cfg_apps = cfg.clone();
        self.update_apps_launcher(move |state| {
            state.set_motion_config(cfg_apps);
            state.set_reduce_motion(effective_rm);
        });
        let cfg_menu = cfg.clone();
        self.broadcast_to_all_menubars(move |state| {
            state.motion_config = cfg_menu.clone();
            state.reduce_motion = effective_rm;
        });
        let cfg_toast = cfg.clone();
        self.update_toast_banner(move |state| {
            state.set_motion_config(cfg_toast);
            state.set_reduce_motion(effective_rm);
        });
        self.popover_handle.update(move |state, _| {
            state.set_motion_config(cfg);
            state.set_reduce_motion(effective_rm);
            if let shell_ui::PopoverContent::ControlCenter(ref mut cc) = state.content {
                cc.reduce_motion = effective_rm;
            }
        });
    }
}

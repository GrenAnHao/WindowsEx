use std::path::{Path, PathBuf};

use windows::Win32::Foundation::RECT;

use super::hidden_registry::normalize_app_key;

/// Modifier keys held during a Dock icon click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DockModifiers {
    pub alt: bool,
    pub ctrl: bool,
    pub win: bool,
    pub shift: bool,
}

/// Single window descriptor belonging to an app for pure Dock click evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockWindowInfo {
    pub hwnd: isize,
    pub is_minimized: bool,
    pub is_hidden: bool,
    pub last_active_seq: u64,
    pub last_minimized_seq: u64,
}

impl DockWindowInfo {
    #[inline]
    pub const fn new(hwnd: isize) -> Self {
        Self {
            hwnd,
            is_minimized: false,
            is_hidden: false,
            last_active_seq: 0,
            last_minimized_seq: 0,
        }
    }
}

/// Windows belonging to another running normal app (used for `Hide Others` / `SingleAppFocus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherAppWindows {
    pub app_id: String,
    pub windows: Vec<DockWindowInfo>,
}

/// Complete input snapshot for evaluating a Dock icon click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockClickInput {
    pub app_id: String,
    pub exe_path: Option<PathBuf>,
    pub launch_path: Option<PathBuf>,
    pub is_running: bool,
    pub is_foreground_app: bool,
    /// Z-ordered front-to-back windows of the clicked app.
    pub windows: Vec<DockWindowInfo>,
    /// Z-ordered front-to-back windows of the previously active app (for `Alt + Click` on foreground).
    pub previous_app_windows: Vec<DockWindowInfo>,
    /// Visible windows of all other running normal apps (for `Ctrl/Win + Alt + Click`).
    pub other_apps_windows: Vec<OtherAppWindows>,
    pub modifiers: DockModifiers,
    pub launch_anim_enabled: bool,
}

impl Default for DockClickInput {
    fn default() -> Self {
        Self {
            app_id: String::new(),
            exe_path: None,
            launch_path: None,
            is_running: false,
            is_foreground_app: false,
            windows: Vec::new(),
            previous_app_windows: Vec::new(),
            other_apps_windows: Vec::new(),
            modifiers: DockModifiers::default(),
            launch_anim_enabled: true,
        }
    }
}

impl DockClickInput {
    /// Returns the preferred launch target (`launch_path` when it exists or is a shell URI,
    /// automatically falling back to an existing `exe_path` if a pinned `.lnk` was deleted).
    pub fn effective_launch_path(&self) -> Option<&Path> {
        let is_usable = |p: &Path| -> bool {
            let s = p.to_string_lossy();
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return false;
            }
            let is_virtual = trimmed.contains(':') && !p.is_absolute();
            is_virtual || p.exists()
        };
        if let Some(lp) = self.launch_path.as_deref()
            && is_usable(lp)
        {
            return Some(lp);
        }
        if let Some(ep) = self.exe_path.as_deref()
            && is_usable(ep)
        {
            return Some(ep);
        }
        self.launch_path.as_deref().or(self.exe_path.as_deref())
    }

    /// Returns the preferred filesystem path to reveal in Explorer (`exe_path`, falling back to `launch_path`).
    pub fn effective_reveal_path(&self) -> Option<&Path> {
        if let Some(ep) = self.exe_path.as_deref()
            && ep.exists()
        {
            return Some(ep);
        }
        if let Some(lp) = self.launch_path.as_deref()
            && lp.exists()
        {
            return Some(lp);
        }
        self.exe_path.as_deref().or(self.launch_path.as_deref())
    }
}

/// Pure decision produced by [`decide_dock_click`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockClickAction {
    /// Branch A: App is not running -> launch executable/shortcut.
    LaunchApp {
        path: Option<PathBuf>,
        should_bounce: bool,
    },
    /// Branch B (background): App is running and has `>= 1` unminimized window -> unhide any
    /// app-hidden windows, bring all unminimized windows to front preserving relative Z-order,
    /// and focus `focus_hwnd`. Never restores or touches already minimized windows.
    ActivateAppPreservingZOrder {
        unhide_hwnds: Vec<isize>,
        z_order_back_to_front: Vec<isize>,
        focus_hwnd: isize,
    },
    /// Branch B (foreground plain click): App is already foreground with visible unminimized
    /// windows -> collapse/minimize its visible windows into the Dock.
    MinimizeForegroundApp {
        primary_hwnd: isize,
        all_hwnds: Vec<isize>,
    },
    /// Branch B (`SingleAppFocus` / `Alt` on foreground): stay front without minimizing.
    ReopenForegroundNoOp { front_hwnd: Option<isize> },
    /// Branch C: App is running and ALL existing windows are `IsIconic` minimized ->
    /// restore and focus ONLY the single most recently minimized window.
    RestoreMostRecentlyMinimized { hwnd: isize },
    /// Branch D: App is running with 0 top-level windows -> reopen/launch main window.
    ReopenEmptyRunningApp {
        path: Option<PathBuf>,
        should_bounce: bool,
    },
    /// `Ctrl/Win + Click` (without `Alt`): reveal executable/shortcut in Explorer.
    RevealInExplorer { path: Option<PathBuf> },
    /// `Alt + Click` on the currently foreground app: hide its visible windows and switch to
    /// the previously active app.
    HideForegroundAndSwitchPrevious {
        app_id: String,
        hide_hwnds: Vec<isize>,
        previous_unhide_hwnds: Vec<isize>,
        previous_z_order_back_to_front: Vec<isize>,
        previous_focus_hwnd: Option<isize>,
    },
    /// `Ctrl/Win + Alt + Click`: activate/restore/launch target app AND hide all other normal apps.
    SingleAppFocus {
        target_action: Box<DockClickAction>,
        hide_others: Vec<(String, Vec<isize>)>,
    },
}

/// Execution summary returned by [`super::execute_dock_click`] for diagnostics & verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockClickOutcome {
    pub action: DockClickAction,
    pub should_bounce: bool,
    pub minimized_calls: usize,
    pub cycled_calls: usize,
    pub restored_hwnds: Vec<isize>,
    pub hidden_hwnds: Vec<isize>,
    pub unhidden_hwnds: Vec<isize>,
    pub z_ordered_hwnds: Vec<isize>,
    pub focused_hwnd: Option<isize>,
    pub launched_path: Option<PathBuf>,
    pub revealed_path: Option<PathBuf>,
}

/// Orders visible windows of a foreground app for flicker-free minimization: all non-foreground
/// secondary windows first (deepest-to-shallowest relative to front-to-back input Z-order),
/// followed strictly LAST by `primary_hwnd`, preventing focus bounce across sibling windows.
pub fn order_minimize_hwnds_secondary_first(primary_hwnd: isize, hwnds: &[isize]) -> Vec<isize> {
    let mut secondaries = Vec::with_capacity(hwnds.len());
    for &h in hwnds {
        if h == 0 || h == primary_hwnd || secondaries.contains(&h) {
            continue;
        }
        secondaries.push(h);
    }
    secondaries.reverse();
    if primary_hwnd != 0 {
        secondaries.push(primary_hwnd);
    }
    secondaries
}

fn pick_most_recently_active_hwnd(windows: &[DockWindowInfo]) -> Option<isize> {
    let mut best: Option<&DockWindowInfo> = None;
    for w in windows {
        if w.hwnd == 0 || w.is_minimized {
            continue;
        }
        match best {
            None => best = Some(w),
            Some(cur) if w.last_active_seq > cur.last_active_seq => best = Some(w),
            _ => {}
        }
    }
    best.map(|w| w.hwnd)
}

fn pick_most_recently_minimized_hwnd(windows: &[DockWindowInfo]) -> Option<isize> {
    let mut best: Option<&DockWindowInfo> = None;
    for w in windows {
        if w.hwnd == 0 || !w.is_minimized {
            continue;
        }
        match best {
            None => best = Some(w),
            Some(cur) if w.last_minimized_seq > cur.last_minimized_seq => best = Some(w),
            _ => {}
        }
    }
    best.map(|w| w.hwnd)
}

fn compute_unhide_and_z_order(windows: &[DockWindowInfo]) -> (Vec<isize>, Vec<isize>, Option<isize>) {
    let mut unhide_hwnds = Vec::new();
    let mut front_to_back = Vec::new();
    for w in windows {
        if w.hwnd == 0 || w.is_minimized {
            continue;
        }
        if w.is_hidden {
            unhide_hwnds.push(w.hwnd);
        }
        front_to_back.push(w.hwnd);
    }
    let focus_hwnd = pick_most_recently_active_hwnd(windows);
    front_to_back.reverse();
    (unhide_hwnds, front_to_back, focus_hwnd)
}

fn decide_normal_activation(
    input: &DockClickInput,
    toggle_minimize_if_foreground: bool,
) -> DockClickAction {
    if !input.is_running {
        return DockClickAction::LaunchApp {
            path: input.effective_launch_path().map(Path::to_path_buf),
            should_bounce: input.launch_anim_enabled && !input.is_foreground_app,
        };
    }

    if input.windows.is_empty() {
        return DockClickAction::ReopenEmptyRunningApp {
            path: input.effective_launch_path().map(Path::to_path_buf),
            should_bounce: input.launch_anim_enabled && !input.is_foreground_app,
        };
    }

    let unminimized: Vec<&DockWindowInfo> = input
        .windows
        .iter()
        .filter(|w| w.hwnd != 0 && !w.is_minimized)
        .collect();

    if !unminimized.is_empty() {
        let has_visible_unminimized = unminimized.iter().any(|w| !w.is_hidden);
        if input.is_foreground_app && has_visible_unminimized {
            let front_hwnd = pick_most_recently_active_hwnd(&input.windows);
            if toggle_minimize_if_foreground {
                let visible_hwnds: Vec<isize> = unminimized
                    .iter()
                    .filter(|w| !w.is_hidden)
                    .map(|w| w.hwnd)
                    .collect();
                let primary_hwnd = front_hwnd
                    .or_else(|| visible_hwnds.first().copied())
                    .unwrap_or(0);
                let ordered_hwnds =
                    order_minimize_hwnds_secondary_first(primary_hwnd, &visible_hwnds);
                return DockClickAction::MinimizeForegroundApp {
                    primary_hwnd,
                    all_hwnds: ordered_hwnds,
                };
            }
            return DockClickAction::ReopenForegroundNoOp { front_hwnd };
        }
        let (unhide_hwnds, z_order_back_to_front, focus_hwnd) =
            compute_unhide_and_z_order(&input.windows);
        if let Some(focus) = focus_hwnd {
            return DockClickAction::ActivateAppPreservingZOrder {
                unhide_hwnds,
                z_order_back_to_front,
                focus_hwnd: focus,
            };
        }
    }

    if let Some(hwnd) = pick_most_recently_minimized_hwnd(&input.windows) {
        return DockClickAction::RestoreMostRecentlyMinimized { hwnd };
    }

    DockClickAction::ReopenEmptyRunningApp {
        path: input.effective_launch_path().map(Path::to_path_buf),
        should_bounce: input.launch_anim_enabled && !input.is_foreground_app,
    }
}

/// Pure, side-effect-free Dock click & modifier decision state machine.
///
/// Precedence order:
/// 1. `(Ctrl || Win) && Alt + Click` -> [`DockClickAction::SingleAppFocus`]
/// 2. `(Ctrl || Win) + Click` -> [`DockClickAction::RevealInExplorer`]
/// 3. `Alt + Click` on foreground app -> [`DockClickAction::HideForegroundAndSwitchPrevious`]
/// 4. `Alt + Click` on background app -> activate without toggle-minimize; plain left-click ->
///    toggle-minimize if foreground, else activate/restore/launch.
pub fn decide_dock_click(input: &DockClickInput) -> DockClickAction {
    let primary_cmd = input.modifiers.ctrl || input.modifiers.win;

    // 1. Ctrl/Win + Alt + Click -> SingleAppFocus (activate/restore/launch target & hide others).
    if primary_cmd && input.modifiers.alt {
        let target_action = decide_normal_activation(input, false);
        let target_key = normalize_app_key(&input.app_id);
        let mut hide_others = Vec::new();
        for other in &input.other_apps_windows {
            if !target_key.is_empty() && normalize_app_key(&other.app_id) == target_key {
                continue;
            }
            let visible_hwnds: Vec<isize> = other
                .windows
                .iter()
                .filter(|w| w.hwnd != 0 && !w.is_minimized && !w.is_hidden)
                .map(|w| w.hwnd)
                .collect();
            if !visible_hwnds.is_empty() {
                hide_others.push((other.app_id.clone(), visible_hwnds));
            }
        }
        return DockClickAction::SingleAppFocus {
            target_action: Box::new(target_action),
            hide_others,
        };
    }

    // 2. Ctrl/Win + Click -> Reveal in Explorer.
    if primary_cmd {
        return DockClickAction::RevealInExplorer {
            path: input.effective_reveal_path().map(Path::to_path_buf),
        };
    }

    // 3. Alt + Click on currently foreground app -> Hide foreground & switch to previous app.
    if input.modifiers.alt && input.is_foreground_app {
        let hide_hwnds: Vec<isize> = input
            .windows
            .iter()
            .filter(|w| w.hwnd != 0 && !w.is_minimized && !w.is_hidden)
            .map(|w| w.hwnd)
            .collect();
        let (previous_unhide_hwnds, previous_z_order_back_to_front, previous_focus_hwnd) =
            compute_unhide_and_z_order(&input.previous_app_windows);
        return DockClickAction::HideForegroundAndSwitchPrevious {
            app_id: input.app_id.clone(),
            hide_hwnds,
            previous_unhide_hwnds,
            previous_z_order_back_to_front,
            previous_focus_hwnd,
        };
    }

    // 4. Plain left-click toggles minimize when foreground; Alt+Click on background app activates.
    decide_normal_activation(input, !input.modifiers.alt)
}

/// Helper verifying whether `rect` overlaps `other` (used to validate no accidental work-area
/// assumptions in dock-click contexts).
#[inline]
pub const fn dock_rect_non_empty(rect: RECT) -> bool {
    rect.right > rect.left && rect.bottom > rect.top
}

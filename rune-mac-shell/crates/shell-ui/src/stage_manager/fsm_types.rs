//! Pure data types and configuration for the Stage Manager deterministic FSM.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use super::matrix3d::{Rect2D, SidebarEdge};

/// Maximum number of recent groups rendered visually in a monitor's 3D sidebar (`6`).
pub const STAGE_SIDEBAR_MAX_VISIBLE_GROUPS: usize = 6;
/// Self-mutation echo suppression window (`150 ms`).
pub const STAGE_SELF_MUTATION_GUARD_MS: u64 = 150;
/// Extended self-mutation echo suppression window armed at flight launch (`650 ms`).
pub const STAGE_FLIGHT_START_GUARD_MS: u64 = 650;
/// Renewal self-mutation echo suppression window armed on flight landing before `SetForegroundWindow` (`300 ms`).
pub const STAGE_FLIGHT_LANDING_GUARD_MS: u64 = 300;
/// Drag-out distance threshold (`> 36.0 DIP`) detaching/merging a sidebar group.
pub const STAGE_DRAG_OUT_MERGE_DIP: f32 = 36.0;
/// Sidebar dock drop-zone strip width (`198.0 DIP`) along the monitor's sidebar edge.
pub const STAGE_DOCK_SNAP_BAND_DIP: f32 = 198.0;
/// Maximum pointer travel (`< 4.0 px`) classifying a desktop wallpaper click as Desktop Reveal.
pub const STAGE_DESKTOP_REVEAL_MAX_MOVE_PX: f32 = 4.0;

/// Unique identifier for a Stage Manager window group.
pub type StageId = u64;

/// Expansion & 3D spatial transition mode for sidebar multi-window groups (1:1 with HTML simulator).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum StageAnimMode {
    /// macOS restrained 3D parallax micro-expansion (`expandOnHover = false`).
    Native,
    /// Horizontal linear strip fan-out (`expandOnHover = true`, default).
    #[default]
    Strip,
    /// Progressive 3D arc fan-out with stepped pitch/Y offsets (`arcAmp = 1.35`).
    Arc,
}

impl StageAnimMode {
    #[inline]
    pub const fn expand_on_hover(self) -> bool {
        !matches!(self, Self::Native)
    }

    #[inline]
    pub const fn flight_arc_amp(self) -> f32 {
        match self {
            Self::Arc => 1.35,
            Self::Native | Self::Strip => 1.0,
        }
    }

    #[inline]
    pub const fn step_x_dip(self) -> f32 {
        match self {
            Self::Native => 0.0,
            Self::Strip => 166.0,
            Self::Arc => 148.0,
        }
    }
}

/// 2nd-order damped spring physics preset driving Stage Manager hover, fan, and flight springs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum StageSpringPreset {
    /// Balanced macOS feel (`k = 400.0`, `zeta = 0.90`).
    #[default]
    Apple,
    /// Crisp underdamped bounce (`k = 480.0`, `zeta = 0.54`).
    Bouncy,
    /// Soft slightly overdamped glide (`k = 190.0`, `zeta = 1.04`).
    Smooth,
}

impl StageSpringPreset {
    /// Returns `(stiffness_k, damping_ratio_zeta)`.
    #[inline]
    pub const fn stiffness_and_zeta(self) -> (f32, f32) {
        match self {
            Self::Apple => (400.0, 0.90),
            Self::Bouncy => (480.0, 0.54),
            Self::Smooth => (190.0, 1.04),
        }
    }

    #[inline]
    pub const fn hover_params(self) -> (f32, f32) {
        self.stiffness_and_zeta()
    }

    #[inline]
    pub const fn fan_params(self) -> (f32, f32) {
        let (k, z) = self.stiffness_and_zeta();
        (k * 0.92, z)
    }

    #[inline]
    pub fn incoming_group_flight_params(self, card_index: usize) -> (f32, f32) {
        match self {
            Self::Apple => ((300.0 - (card_index as f32) * 14.0).max(180.0), 0.56),
            Self::Bouncy => ((380.0 - (card_index as f32) * 14.0).max(200.0), 0.44),
            Self::Smooth => ((190.0 * 0.82 - (card_index as f32) * 16.0).max(160.0), 1.04),
        }
    }

    #[inline]
    pub fn incoming_single_flight_params(self) -> (f32, f32) {
        match self {
            Self::Apple => (320.0, 0.54),
            Self::Bouncy => (400.0, 0.42),
            Self::Smooth => (160.0, 1.04),
        }
    }

    #[inline]
    pub fn outgoing_flight_params(self, card_index: usize) -> (f32, f32) {
        match self {
            Self::Apple => ((300.0 - (card_index as f32) * 14.0).max(180.0), 0.72),
            Self::Bouncy => ((340.0 - (card_index as f32) * 14.0).max(180.0), 0.56),
            Self::Smooth => ((190.0 * 0.78 - (card_index as f32) * 14.0).max(150.0), 1.04),
        }
    }
}

/// Persistent user configuration for Stage Manager (`%APPDATA%\rune-mac-shell\stage_manager.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageManagerConfig {
    pub enabled: bool,
    /// Shows the left/right 3D recent-apps sidebar strip when true.
    pub show_recent_apps_sidebar: bool,
    /// Clicking empty desktop wallpaper temporarily reveals desktop icons and hides active stage.
    pub click_wallpaper_to_reveal_desktop: bool,
    /// `true`: All windows of the same app automatically join the same group (All at Once).
    /// `false`: New windows open individually (One at a Time) unless explicitly combined.
    pub group_same_app_windows_together: bool,
    /// Forces every monitor's sidebar to dock on the left edge even on interior seams.
    pub force_left_on_all_monitors: bool,
    /// Sidebar group expansion & 3D transition style (`Native` / `Strip` / `Arc`).
    pub anim_mode: StageAnimMode,
    /// 2nd-order damped spring physics preset (`Apple` / `Bouncy` / `Smooth`).
    pub spring_preset: StageSpringPreset,
}

impl Default for StageManagerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            show_recent_apps_sidebar: true,
            click_wallpaper_to_reveal_desktop: true,
            group_same_app_windows_together: true,
            force_left_on_all_monitors: false,
            anim_mode: StageAnimMode::Strip,
            spring_preset: StageSpringPreset::Apple,
        }
    }
}

/// Snapshot metadata tracked per managed top-level window.
#[derive(Clone, Debug, PartialEq)]
pub struct StageWindowRecord {
    pub hwnd: isize,
    /// Creator process ID captured via `GetWindowThreadProcessId` for exit watching & ABA guard.
    pub owner_pid: u32,
    pub monitor_device: String,
    pub app_key: String,
    pub desktop_rect_dip: Rect2D,
    pub dpi_scale: f32,
    pub is_minimized: bool,
    pub owned_popups: Vec<isize>,
    pub pre_drag_rect_dip: Option<Rect2D>,
    /// Remembers the sidebar group this window was single-extracted from so switching away
    /// or minimizing automatically flies it back to rejoin its sibling windows.
    pub origin_stage_id: Option<StageId>,
}

/// A window group inside a monitor workspace (ordered back-to-front in `windows`; `windows.last()`
/// is the frontmost focused window in the group).
#[derive(Clone, Debug, PartialEq)]
pub struct StageGroup {
    pub id: StageId,
    pub app_keys: Vec<String>,
    /// Window HWNDs ordered backmost (`[0]`) to frontmost (`windows.last()`).
    pub windows: Vec<isize>,
}

impl StageGroup {
    pub fn contains_hwnd(&self, hwnd: isize) -> bool {
        self.windows.contains(&hwnd)
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    /// Returns window HWNDs ordered frontmost-first (`[0]` = top active window).
    pub fn windows_front_to_back(&self) -> Vec<isize> {
        self.windows.iter().copied().rev().collect()
    }

    #[inline]
    pub fn frontmost_hwnd(&self) -> Option<isize> {
        self.windows.last().copied()
    }
}

/// Per-monitor layout context passed into drag-drop / occlusion queries.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorStageLayoutHint {
    pub device: String,
    pub work_rect_dip: Rect2D,
    pub edge: SidebarEdge,
    pub slot_rects_dip: Vec<Rect2D>,
}

/// Saved starting context when a managed window enters `EVENT_SYSTEM_MOVESIZESTART`.
#[derive(Clone, Debug, PartialEq)]
pub struct StageMoveContext {
    pub hwnd: isize,
    pub src_monitor: String,
    pub pre_drag_rect_dip: Rect2D,
}

/// Isolated Stage Manager workspace for a single physical monitor (`MONITORINFOEXW::szDevice`).
#[derive(Clone, Debug, Default)]
pub struct MonitorWorkspace {
    pub device: String,
    pub active_stage: Option<StageId>,
    /// LRU-ordered background groups (unbounded; `[scroll_offset..+6]` rendered in the sidebar).
    pub sidebar_lru: VecDeque<StageId>,
    /// First visible index into `sidebar_lru` controlled via `WM_MOUSEWHEEL` when `len > 6`.
    pub scroll_offset: usize,
    /// Stage temporarily tucked aside during Desktop Reveal so a second desktop click recalls it.
    pub desktop_revealed_stage: Option<StageId>,
    /// Most recently stowed stage ID (from Desktop Reveal or last-window minimize) for clean restore.
    pub last_stowed_stage: Option<StageId>,
    /// True while a 3D flight transition on this monitor has not yet landed & committed foreground.
    pub transition_in_progress: bool,
    /// Epoch ms when `transition_in_progress` was armed (self-heals after `450 ms` if needed).
    pub transition_started_ms: u64,
    /// Suppresses external foreground echoes temporarily (e.g. after last-window minimize to empty desktop).
    pub suppress_external_fg_until_ms: u64,
    pub groups: HashMap<StageId, StageGroup>,
}

impl MonitorWorkspace {
    pub fn new(device: impl Into<String>) -> Self {
        Self {
            device: device.into(),
            ..Default::default()
        }
    }

    #[inline]
    pub fn clamp_scroll_offset(&mut self) {
        let max_off = self.sidebar_lru.len().saturating_sub(STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
        self.scroll_offset = self.scroll_offset.min(max_off);
    }

    /// Scrolls the visible sidebar window (`delta_steps > 0` scrolls down toward older groups).
    pub fn scroll_sidebar(&mut self, delta_steps: i32) -> bool {
        let prev = self.scroll_offset;
        let max_off = self.sidebar_lru.len().saturating_sub(STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
        if delta_steps < 0 {
            self.scroll_offset = prev.saturating_sub(delta_steps.unsigned_abs() as usize);
        } else {
            self.scroll_offset = prev.saturating_add(delta_steps as usize).min(max_off);
        }
        self.scroll_offset != prev
    }

    /// Returns up to `STAGE_SIDEBAR_MAX_VISIBLE_GROUPS` (6) visible sidebar group IDs from `scroll_offset`.
    pub fn visible_sidebar_ids(&self) -> Vec<StageId> {
        let max_off = self.sidebar_lru.len().saturating_sub(STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
        let offset = self.scroll_offset.min(max_off);
        self.sidebar_lru
            .iter()
            .copied()
            .skip(offset)
            .take(STAGE_SIDEBAR_MAX_VISIBLE_GROUPS)
            .collect()
    }

    /// Maps a visible slot index (`0..6`) to its true index inside `sidebar_lru`.
    #[inline]
    pub fn visible_slot_to_lru_index(&self, vis_slot_idx: usize) -> Option<usize> {
        let max_off = self.sidebar_lru.len().saturating_sub(STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
        let offset = self.scroll_offset.min(max_off);
        let lru_idx = offset.checked_add(vis_slot_idx)?;
        if vis_slot_idx < STAGE_SIDEBAR_MAX_VISIBLE_GROUPS && lru_idx < self.sidebar_lru.len() {
            Some(lru_idx)
        } else {
            None
        }
    }

    /// Returns how many additional groups exist off-screen (`len > 6`) for the `"+N"` overflow pill.
    #[inline]
    pub fn sidebar_overflow_count(&self) -> usize {
        if self.sidebar_lru.len() <= STAGE_SIDEBAR_MAX_VISIBLE_GROUPS {
            return 0;
        }
        let max_off = self.sidebar_lru.len().saturating_sub(STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
        let offset = self.scroll_offset.min(max_off);
        let below = self
            .sidebar_lru
            .len()
            .saturating_sub(offset + STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
        if below > 0 { below } else { offset }
    }

    pub fn find_group_for_hwnd(&self, hwnd: isize) -> Option<StageId> {
        self.groups
            .iter()
            .find(|(_, g)| g.contains_hwnd(hwnd))
            .map(|(&id, _)| id)
    }

    pub fn find_group_for_app(&self, app_key: &str) -> Option<StageId> {
        if let Some(active_id) = self.active_stage
            && let Some(g) = self.groups.get(&active_id)
            && g.app_keys.iter().any(|k| k == app_key)
        {
            return Some(active_id);
        }
        for &id in &self.sidebar_lru {
            if let Some(g) = self.groups.get(&id)
                && g.app_keys.iter().any(|k| k == app_key)
            {
                return Some(id);
            }
        }
        None
    }

    pub(super) fn push_sidebar_front(&mut self, id: StageId) {
        self.sidebar_lru.retain(|&x| x != id);
        self.sidebar_lru.push_front(id);
        self.scroll_offset = 0;
    }

    pub(super) fn remove_empty_group(&mut self, id: StageId) {
        if self.groups.get(&id).is_some_and(StageGroup::is_empty) {
            self.groups.remove(&id);
            self.sidebar_lru.retain(|&x| x != id);
            if self.active_stage == Some(id) {
                self.active_stage = None;
            }
            if self.desktop_revealed_stage == Some(id) {
                self.desktop_revealed_stage = None;
            }
            self.clamp_scroll_offset();
        }
    }
}

/// Side-effect instructions emitted by [`super::fsm::StageManagerEngine`] transitions.
#[derive(Clone, Debug, PartialEq)]
pub enum StageEffect {
    BeginFlightTransition {
        monitor: String,
        incoming_slot: Option<usize>,
        incoming_hwnds: Vec<isize>,
        outgoing_hwnds: Vec<isize>,
    },
    ShowWindowGroup {
        monitor: String,
        hwnds: Vec<isize>,
        focus_hwnd: Option<isize>,
    },
    CloakWindowGroup {
        monitor: String,
        hwnds: Vec<isize>,
    },
    RestorePreDragBounds {
        hwnd: isize,
        rect_dip: Rect2D,
    },
    RefreshMonitorDpi {
        hwnd: isize,
        monitor: String,
        dpi_scale: f32,
    },
    MarkSelfMutation(Vec<isize>),
}

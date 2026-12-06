//! Dock state, hit-testing, press-snapshot click semantics, drag/reorder/unpin, recents
//! composition, icon overrides, attention peeks, and live badge annotations.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use shell_compositor::DockDragCaptureHandle;
use shell_ui::{
    DockBoundsDip, DockItemState, DockLayoutConfig, DockState, DownloadsStackViewState, UiLocale,
    compute_dock_pill_bounds_for_layout_with_metrics, is_virtual_apps_launcher_id,
    next_dark_running_dots_for_luma,
};
use shell_win32::{
    APPS_LAUNCHER_APP_ID, ActionCenterToast, AppsRecentStore, DOCK_FISHEYE_HEADROOM_DIP,
    DOCK_ICON_SIZE, DockAppEntry, DockClickInput, DockModifiers, DockSnapshot, DockWindowInfo,
    IconOverrideStore, MAX_DOCK_ICON_SIZE_DIP, MAX_DOCK_MAGNIFY_PERCENT, MAX_RECENT_APPS,
    MIN_DOCK_ICON_SIZE_DIP, MIN_DOCK_MAGNIFY_PERCENT, OtherAppWindows, PinStore, PinnedShortcut,
    RecentAppRecord, RecentAppStore, ScreenRectPx, ShellSettings, WindowFlashEvent,
    compute_bgra_mean_luma, compute_unread_badge_count, current_windows_filetime,
    extract_icon_for_app, extract_icon_from_hwnd, get_foreground_info, is_hwnd_app_hidden,
    query_action_center_toasts, resolve_downloads_folder,
};

use crate::layout::{ShellWindowLayout, dock_scale_metrics_for_layout};
use crate::watchdog::monotonic_now_ms;

use super::runtime::{PendingDockUiItems, ShellRuntime};

/// Global lock-free mirror of whether a Dock-anchored popover (context menu, Window Fan,
/// Downloads Stack) is currently open so `shell_dock_poll` immediately clamps upward Dock hit
/// headroom without taking any runtime lock.
pub(super) static DOCK_POPOVER_OPEN_GLOBAL: AtomicBool = AtomicBool::new(false);

/// Returns `true` when any Dock-anchored popover is currently open in live mode.
#[allow(dead_code)]
#[inline]
pub fn is_dock_popover_open_global() -> bool {
    DOCK_POPOVER_OPEN_GLOBAL.load(Ordering::Acquire)
}

/// Computes the physical screen-space expanded interactive bounding box for keeping a peeked Dock
/// open using [`DockBoundsDip`] coordinates.
#[allow(dead_code)]
#[inline]
pub fn compute_expanded_dock_keep_open_rect_px(
    dock_window_origin_px: (i32, i32),
    monitor_bottom_px: i32,
    resting_pill_dip: DockBoundsDip,
    animated_x_span_dip: (f32, f32),
    scale: f32,
) -> ScreenRectPx {
    shell_win32::compute_expanded_dock_keep_open_rect_px(
        dock_window_origin_px,
        monitor_bottom_px,
        (
            resting_pill_dip.x,
            resting_pill_dip.y,
            resting_pill_dip.width,
            resting_pill_dip.height,
        ),
        animated_x_span_dip,
        scale,
    )
}


/// Per-application debounce interval (`5.0 s`) for incoming `HSHELL_FLASH` attention bounces.
pub const FLASH_ATTENTION_DEBOUNCE_MS: u64 = 5_000;
/// Temporary auto-hide peek duration (`5500 ms`) when a background app flashes on an auto-hidden Dock.
#[allow(dead_code)]
pub const FLASH_ATTENTION_PEEK_MS: u64 = 5_500;

/// Computes mean BT.709 luminance `[0.0, 1.0]` over the bottom 15% strip of a top-down 32bpp
/// `BGRA` wallpaper buffer (`width x height`), matching the region directly behind the Dock.
pub fn compute_wallpaper_bottom_strip_luma(bgra: &[u8], width: u32, height: u32) -> Option<f32> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(4)?;
    let total_bytes = row_bytes.checked_mul(height as usize)?;
    if bgra.len() < total_bytes {
        return None;
    }
    let strip_rows = ((height as f32 * 0.15).ceil() as usize).clamp(1, height as usize);
    let start_row = (height as usize).saturating_sub(strip_rows);
    let start_byte = start_row.checked_mul(row_bytes)?;
    Some(compute_bgra_mean_luma(&bgra[start_byte..total_bytes]))
}


/// Returns `true` when dropping files onto a Dock app icon should trigger a cold-launch bounce
/// (strictly when the target app is not yet running and `Reduce Motion` is disabled).
#[inline]
pub const fn should_trigger_drop_launch_bounce(is_running: bool, reduce_motion: bool) -> bool {
    !is_running && !reduce_motion
}

/// Slot resolved from a Dock-local DIP coordinate (`WM_LBUTTONDOWN` hold / `WM_DROPFILES` / OLE drop).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum DockSlotHit {
    App {
        index: usize,
        entry: DockAppEntry,
        anchor_x_dip: f32,
    },
    DownloadsStack {
        anchor_x_dip: f32,
    },
    RecycleBin {
        anchor_x_dip: f32,
    },
}

/// Synchronized live (non-leaving) Dock slot geometry snapshot mirrored from `DockState` so
/// synchronous hit-testing (such as COM `IDropTarget::DragOver` / `Drop`) obeys auto-shrink metrics
/// and skips departing `leaving == true` tombstones without shifting target indices.
#[derive(Debug, Clone)]
pub(super) struct DockLiveHitSnapshot {
    resting_pill: DockBoundsDip,
    effective_icon_dip: f32,
    /// `(visual_slot_index, center_x_dip_in_window, app_id)` for live non-leaving app slots.
    live_apps: Vec<(usize, f32, String)>,
    /// Optional Downloads Stack `(visual_slot_index, center_x_dip_in_window)` when enabled.
    downloads_stack: Option<(usize, f32)>,
    /// `(visual_slot_index, center_x_dip_in_window)` for the trailing Recycle Bin slot.
    recycle_bin: (usize, f32),
}

fn write_dock_live_hit_snapshot(
    live_hit: &RwLock<Option<DockLiveHitSnapshot>>,
    pill_height_bits: &AtomicU32,
    state: &DockState,
) {
    let rest = state.current_resting_bounds();
    let pill_h = state.current_pill_height_dip();
    if pill_h.is_finite() && pill_h > 0.0 {
        pill_height_bits.store(pill_h.to_bits(), Ordering::Release);
    }
    let mut live_apps = Vec::with_capacity(state.items.len());
    for (idx, item) in state.items.iter().enumerate() {
        if !state.is_slot_leaving(idx) {
            live_apps.push((idx, state.slot_anchor_x_dip(idx), item.app_id.clone()));
        }
    }
    let downloads_stack = state
        .downloads_stack_slot_index()
        .map(|dl_idx| (dl_idx, state.slot_anchor_x_dip(dl_idx)));
    let trash_idx = state.recycle_bin_slot_index();
    let recycle_bin = (trash_idx, state.slot_anchor_x_dip(trash_idx));
    *live_hit.write().unwrap_or_else(|e| e.into_inner()) = Some(DockLiveHitSnapshot {
        resting_pill: rest,
        effective_icon_dip: state.effective_icon_dip(),
        live_apps,
        downloads_stack,
        recycle_bin,
    });
}

/// Tracks monotonic activation & minimization sequence numbers across `WindowTracker` snapshots
/// so Dock click branches B1 / C / `Alt+Click` pick the exact MRU windows deterministically.
#[derive(Debug, Default)]
pub struct DockWindowSeqTracker {
    seq: u64,
    active_seq: HashMap<isize, u64>,
    minimized_seq: HashMap<isize, u64>,
    last_minimized_state: HashMap<isize, bool>,
    last_fg_hwnd: isize,
    current_fg_app_id: Option<String>,
    prev_fg_app_id: Option<String>,
}

impl DockWindowSeqTracker {
    pub fn observe_snapshot(&mut self, snap: &DockSnapshot) {
        let mut live_hwnds = HashSet::new();
        let fg_hwnd = snap.foreground.hwnd;
        let mut fg_app_id: Option<String> = None;

        for app in &snap.apps {
            let app_owns_fg = fg_hwnd != 0
                && (app.hwnds.contains(&fg_hwnd) || app.windows.iter().any(|w| w.hwnd == fg_hwnd));
            if app_owns_fg {
                fg_app_id = Some(app.app_id.clone());
            }
            for w in &app.windows {
                live_hwnds.insert(w.hwnd);
                let prev_min = self
                    .last_minimized_state
                    .get_key_value(&w.hwnd)
                    .map(|(_, &v)| v)
                    .unwrap_or(false);
                if w.is_minimized && !prev_min {
                    self.seq = self.seq.saturating_add(1);
                    self.minimized_seq.insert(w.hwnd, self.seq);
                } else if !w.is_minimized && !self.active_seq.contains_key(&w.hwnd) {
                    self.seq = self.seq.saturating_add(1);
                    self.active_seq.insert(w.hwnd, self.seq);
                }
                self.last_minimized_state.insert(w.hwnd, w.is_minimized);
            }
        }

        if fg_hwnd != 0 && fg_hwnd != self.last_fg_hwnd {
            self.seq = self.seq.saturating_add(1);
            self.active_seq.insert(fg_hwnd, self.seq);
            self.last_fg_hwnd = fg_hwnd;
            if fg_app_id.is_some() && fg_app_id != self.current_fg_app_id {
                self.prev_fg_app_id = self.current_fg_app_id.take();
                self.current_fg_app_id = fg_app_id;
            }
        } else if fg_app_id.is_some() && self.current_fg_app_id.is_none() {
            self.current_fg_app_id = fg_app_id;
        }

        self.active_seq.retain(|h, _| live_hwnds.contains(h));
        self.minimized_seq.retain(|h, _| live_hwnds.contains(h));
        self.last_minimized_state
            .retain(|h, _| live_hwnds.contains(h));
    }

    pub fn active_seq_for(&self, hwnd: isize) -> u64 {
        self.active_seq
            .get_key_value(&hwnd)
            .map(|(_, &v)| v)
            .unwrap_or(0)
    }

    pub fn minimized_seq_for(&self, hwnd: isize) -> u64 {
        self.minimized_seq
            .get_key_value(&hwnd)
            .map(|(_, &v)| v)
            .unwrap_or(0)
    }
}


/// Constructs the virtual pinned [`PinnedShortcut`] representing the Dock Apps Launcher (`rune:apps`).
pub fn make_apps_launcher_pin(locale: UiLocale) -> PinnedShortcut {
    PinnedShortcut {
        app_id: APPS_LAUNCHER_APP_ID.to_string(),
        title: locale.strings().dock_apps_label.to_string(),
        exe_path: None,
        launch_path: PathBuf::from(APPS_LAUNCHER_APP_ID),
        profile_directory: None,
    }
}

/// Synchronizes the virtual `rune:apps` pinned slot in `pin_store` with `show_apps_launcher`:
/// - When `true` and absent, inserts `rune:apps` at index `0` (preserving user-chosen index if
///   already present).
/// - When `false` and present, removes `rune:apps` from `pin_store`.
pub fn sync_apps_launcher_pin(
    pin_store: &mut PinStore,
    show_apps_launcher: bool,
    locale: UiLocale,
) -> bool {
    let existing_idx = pin_store
        .pins()
        .iter()
        .position(|p| is_virtual_apps_launcher_id(&p.app_id));
    if show_apps_launcher {
        if existing_idx.is_none() {
            let added = pin_store
                .pin_app(make_apps_launcher_pin(locale))
                .unwrap_or(false);
            if added {
                let last_idx = pin_store.pins().len().saturating_sub(1);
                if last_idx > 0 {
                    let _ = pin_store.move_pin(last_idx, 0);
                }
                return true;
            }
        }
        false
    } else if existing_idx.is_some() {
        pin_store.unpin_app(APPS_LAUNCHER_APP_ID).unwrap_or(false)
    } else {
        false
    }
}


/// Maximum lifetime of a captured [`DockPressSnapshot`] before expiry.
pub const DOCK_PRESS_SNAPSHOT_MAX_AGE: Duration = Duration::from_secs(15);

/// Grace interval after `WM_LBUTTONUP` (`PointerUp`) during which Rune's synchronous click
/// dispatch consumes the [`DockPressSnapshot`] captured at `WM_LBUTTONDOWN` (`PointerDown`).
pub const DOCK_PRESS_RELEASE_GRACE: Duration = Duration::from_millis(250);

/// Foreground window/app ownership captured synchronously at `WM_LBUTTONDOWN` (`PointerDown`)
/// on the Dock surface so `WM_LBUTTONUP` click execution decides minimize vs. activate strictly
/// from press-time ownership (immune to mid-click focus drift).
#[derive(Clone, Debug)]
pub struct DockPressSnapshot {
    pub fg_hwnd: isize,
    pub fg_app_id: Option<String>,
    #[allow(dead_code)]
    pub pressed_app_id: Option<String>,
    pub active_app_ids: HashSet<String>,
    pub remembered_dock_fg: Option<String>,
    pub captured_at: Instant,
    pub released_at: Option<Instant>,
}

impl DockPressSnapshot {
    /// Returns `true` if this press-time snapshot is still valid at `now`.
    #[inline]
    pub fn is_valid_at(&self, now: Instant) -> bool {
        if now.saturating_duration_since(self.captured_at) > DOCK_PRESS_SNAPSHOT_MAX_AGE {
            return false;
        }
        self.released_at
            .is_none_or(|rel| now.saturating_duration_since(rel) <= DOCK_PRESS_RELEASE_GRACE)
    }
}


impl ShellRuntime {
    /// Computes the screen-pixel resting rectangle `(x, y, w, h)` of the Dock slot matching
    /// `app_id` or `hwnd_fallback`, defaulting to the centered Dock slot when unmatched.
    /// HWNDs of `app_id`'s tracked windows (visible windows first, then app-hidden HWNDs),
    /// used to consult the Genie FSM before any Win32 probe on a Dock icon click.
    pub fn dock_app_hwnds(&self, app_id: &str) -> Vec<isize> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let Some(entry) = entries.iter().find(|e| e.app_id == app_id) else {
            return Vec::new();
        };
        let mut out: Vec<isize> = entry
            .windows
            .iter()
            .map(|w| w.hwnd)
            .filter(|&h| h != 0)
            .collect();
        for raw in shell_win32::hidden_app_hwnds(&entry.app_id) {
            if raw != 0 && !out.contains(&raw) {
                out.push(raw);
            }
        }
        out
    }

    pub fn dock_slot_screen_rect_px(
        &self,
        app_id: Option<&str>,
        hwnd_fallback: isize,
    ) -> (f64, f64, f64, f64) {
        let layout = self.current_dock_layout();
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let app_count = entries.len();
        let slot_idx = entries
            .iter()
            .position(|e| {
                let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
                let hwnd_match = hwnd_fallback != 0
                    && (e.hwnds.contains(&hwnd_fallback)
                        || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
                id_match || hwnd_match
            })
            .unwrap_or(app_count / 2);

        let cfg = self.current_dock_layout_config(&entries);
        let metrics = dock_scale_metrics_for_layout(app_count, &cfg, layout.monitor_width_dip());
        let rest = compute_dock_pill_bounds_for_layout_with_metrics(
            layout.dock_size_dip.0,
            layout.dock_size_dip.1,
            app_count,
            &cfg,
            &metrics,
        );
        let center_x_dip = f64::from(
            rest.x + metrics.slot_center_x_for_layout(slot_idx, app_count, cfg.pinned_count),
        );
        let top_y_dip = f64::from(rest.y + metrics.pad_top_dip);
        let size_dip = f64::from(metrics.effective_icon_dip);
        let scale = layout.scale.max(0.5);
        let win_x = f64::from(self.dock_window_pos_x_px.load(Ordering::Acquire));
        let win_y = f64::from(self.dock_window_pos_y_px.load(Ordering::Acquire));
        // When the Dock is hidden (AutoHide / SmartDodge), Genie funnels directly toward
        // `(slot_x, monitor_bottom)` off-screen without popping the Dock pill into view.
        let slot_y_px = if self.dock_currently_hidden.load(Ordering::Acquire) {
            f64::from(layout.monitor_bounds_px().bottom)
        } else {
            win_y + top_y_dip * scale
        };

        (
            win_x + (center_x_dip - size_dip * 0.5) * scale,
            slot_y_px,
            size_dip * scale,
            size_dip * scale,
        )
    }

    /// Resolves the best existing launch target (`launch_path` or `exe_path`) for `app_id` or `hwnd_fallback`.
    pub fn relaunch_path_for_app(
        &self,
        app_id: Option<&str>,
        hwnd_fallback: isize,
    ) -> Option<PathBuf> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let entry = entries.iter().find(|e| {
            let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
            let hwnd_match = hwnd_fallback != 0
                && (e.hwnds.contains(&hwnd_fallback)
                    || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
            id_match || hwnd_match
        })?;
        if let Some(ref lp) = entry.launch_path {
            let s = lp.to_string_lossy();
            if (s.contains(':') && !lp.is_absolute()) || lp.exists() {
                return Some(lp.clone());
            }
        }
        if let Some(ref ep) = entry.exe_path {
            let s = ep.to_string_lossy();
            if (s.contains(':') && !ep.is_absolute()) || ep.exists() {
                return Some(ep.clone());
            }
        }
        entry.launch_path.clone().or_else(|| entry.exe_path.clone())
    }

    /// Extracts a straight-alpha RGBA app icon (`w`, `h`, bytes) matching `app_id` or `hwnd_fallback`.
    #[allow(dead_code)]
    pub fn icon_straight_rgba_for_app(
        &self,
        app_id: Option<&str>,
        hwnd_fallback: isize,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let entry_opt = {
            let entries = self
                .dock_entries
                .read()
                .unwrap_or_else(|e| e.into_inner());
            entries
                .iter()
                .find(|e| {
                    let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
                    let hwnd_match = hwnd_fallback != 0
                        && (e.hwnds.contains(&hwnd_fallback)
                            || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
                    id_match || hwnd_match
                })
                .cloned()
        };
        if let Some(ref entry) = entry_opt
            && let Ok(icon) = extract_icon_for_app(entry, DOCK_ICON_SIZE)
        {
            return Some((icon.width, icon.height, icon.to_straight_rgba()));
        }
        if hwnd_fallback != 0
            && let Ok(icon) = extract_icon_from_hwnd(hwnd_fallback)
        {
            return Some((icon.width, icon.height, icon.to_straight_rgba()));
        }
        None
    }

    /// Computes live `unread_count` values (window titles + unseen Action Center toasts) on
    /// `entries` and advances the seen watermark for the foreground app owning `foreground_hwnd`.
    pub fn annotate_dock_unread_counts(
        &self,
        entries: &mut [DockAppEntry],
        foreground_hwnd: isize,
    ) -> bool {
        if !self.dock_badges_enabled() {
            let mut changed = false;
            for entry in entries.iter_mut() {
                if entry.unread_count != 0 {
                    entry.unread_count = 0;
                    changed = true;
                }
            }
            return changed;
        }

        let mut seen = self.badge_seen.lock().unwrap_or_else(|e| e.into_inner());
        let toasts = self
            .latest_toasts
            .read()
            .unwrap_or_else(|e| e.into_inner());

        if foreground_hwnd != 0 && !self.is_own_hwnd(foreground_hwnd) {
            for entry in entries.iter() {
                let owns_fg = entry.is_active
                    || entry.hwnds.contains(&foreground_hwnd)
                    || entry.windows.iter().any(|w| w.hwnd == foreground_hwnd);
                if owns_fg {
                    let stem = entry
                        .exe_path
                        .as_deref()
                        .and_then(|p| p.file_stem())
                        .and_then(|s| s.to_str());
                    // Only advance and persist `badge_seen.json` when the foreground app actually
                    // has unseen Action Center toasts to acknowledge — never rewrite disk every 3s
                    // at idle!
                    if seen.count_unseen_for_app(&entry.app_id, stem, &toasts) > 0 {
                        let now_ft = current_windows_filetime();
                        seen.mark_seen(&entry.app_id, now_ft);
                        if let Some(stem) = stem {
                            seen.mark_seen(stem, now_ft);
                        }
                    }
                    break;
                }
            }
        }

        let mut changed = false;
        for entry in entries.iter_mut() {
            let titles: Vec<&str> = entry.windows.iter().map(|w| w.title.as_str()).collect();
            let exe_stem = entry
                .exe_path
                .as_deref()
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str());
            let next = compute_unread_badge_count(
                &titles,
                &entry.app_id,
                exe_stem,
                &toasts,
                &seen,
            );
            if entry.unread_count != next {
                entry.unread_count = next;
                changed = true;
            }
        }
        changed
    }

    /// Refreshes Action Center toasts (`wpndatabase.db`) off the UI thread and updates Dock badge
    /// counts in place when changed (used for one-shot startup seed when WPN starts).
    pub fn refresh_action_center_badges(&self) {
        if !self.dock_badges_enabled() {
            return;
        }
        let next_toasts = query_action_center_toasts();
        self.apply_latest_toasts_to_dock_badges(next_toasts);
    }

    /// Event-driven Dock unread badge update derived directly from in-memory
    /// [`crate::os_services::SystemNotificationItem`]s (zero SQLite reads, 0 Hz idle polling).
    pub fn sync_dock_badges_from_notifications(
        &self,
        items: &[crate::os_services::SystemNotificationItem],
    ) {
        if !self.dock_badges_enabled() {
            return;
        }
        let next_toasts: Vec<ActionCenterToast> = items
            .iter()
            .filter_map(|it| {
                let app_id = it.app_id.trim().to_ascii_lowercase();
                (!app_id.is_empty()).then_some(ActionCenterToast {
                    app_id,
                    arrival_time: it.creation_filetime,
                })
            })
            .collect();
        self.apply_latest_toasts_to_dock_badges(next_toasts);
    }

    fn apply_latest_toasts_to_dock_badges(&self, next_toasts: Vec<ActionCenterToast>) {
        {
            let mut guard = self
                .latest_toasts
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = next_toasts;
        }
        let fg = self.active_foreground_hwnd.load(Ordering::Acquire);
        let updated_counts: Option<Vec<u32>> = {
            let mut entries = self
                .dock_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if self.annotate_dock_unread_counts(&mut entries, fg) {
                Some(entries.iter().map(|e| e.unread_count).collect())
            } else {
                None
            }
        };
        if let Some(counts) = updated_counts {
            self.dock_handle.update_if(move |state, _| {
                state.sync_unread_counts(&counts)
            });
            self.wake_dock_surface();
        }
    }


    /// Lock-free Dock compositor position & animated horizontal span updates for the autohide poller.
    #[inline]
    pub fn publish_dock_window_pos(&self, pos_px: (i32, i32)) {
        self.dock_window_pos_x_px.store(pos_px.0, Ordering::Relaxed);
        self.dock_window_pos_y_px.store(pos_px.1, Ordering::Relaxed);
    }

    #[inline]
    pub fn dock_window_pos_px(&self) -> (i32, i32) {
        (
            self.dock_window_pos_x_px.load(Ordering::Relaxed),
            self.dock_window_pos_y_px.load(Ordering::Relaxed),
        )
    }

    #[inline]
    pub fn publish_dock_anim_x_span(&self, min_x: f32, max_x: f32) {
        self.dock_anim_x_min_bits
            .store(min_x.to_bits(), Ordering::Relaxed);
        self.dock_anim_x_max_bits
            .store(max_x.to_bits(), Ordering::Relaxed);
        self.dock_anim_valid.store(true, Ordering::Release);
    }

    #[inline]
    pub fn dock_anim_x_span_dip(&self, fallback: DockBoundsDip) -> (f32, f32) {
        if !self.dock_anim_valid.load(Ordering::Acquire) {
            return (fallback.x, fallback.x + fallback.width);
        }
        let min_x = f32::from_bits(self.dock_anim_x_min_bits.load(Ordering::Relaxed));
        let max_x = f32::from_bits(self.dock_anim_x_max_bits.load(Ordering::Relaxed));
        if min_x.is_finite() && max_x.is_finite() && max_x >= min_x {
            (min_x, max_x)
        } else {
            (fallback.x, fallback.x + fallback.width)
        }
    }

    #[inline]
    pub fn dock_hit_contains_screen_point(&self, screen_x: i32, screen_y: i32) -> bool {
        let (wx, wy) = self.dock_window_pos_px();
        self.dock_hit_regions
            .contains_point(screen_x - wx, screen_y - wy)
    }

    /// Returns `true` if `desired_click_through` differs from the last applied `WS_EX_TRANSPARENT`
    /// state and records the new state.
    #[inline]
    pub fn should_apply_dock_click_through(&self, desired_click_through: bool) -> bool {
        self.dock_click_through_applied
            .swap(desired_click_through, Ordering::AcqRel)
            != desired_click_through
    }

    /// Stores the latest Dock UI items, non-running recent app IDs, and optional resize layout
    /// for coalesced UI-thread drain.
    pub fn store_pending_dock_items(
        &self,
        resized_layout: Option<ShellWindowLayout>,
        items: Vec<DockItemState>,
        recent_ids: Vec<String>,
    ) {
        let mut guard = self
            .pending_ui_dock_items
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let merged_layout = match guard.take() {
            Some((prev_layout, _, _)) => resized_layout.or(prev_layout),
            None => resized_layout,
        };
        *guard = Some((merged_layout, items, recent_ids));
    }

    pub fn take_pending_dock_items(&self) -> Option<PendingDockUiItems> {
        self.pending_ui_dock_items
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }


    #[inline]
    pub fn set_dock_long_press_consumed(&self, consumed: bool) {
        self.dock_long_press_consumed
            .store(consumed, Ordering::Release);
    }

    #[inline]
    pub fn take_dock_long_press_consumed(&self) -> bool {
        self.dock_long_press_consumed.swap(false, Ordering::AcqRel)
    }

    /// Registers or clears the lock-free [`DockDragCaptureHandle`] obtained from the Dock window's
    /// [`shell_compositor::ClickThroughSubclass`].
    pub fn set_dock_drag_capture_handle(&self, handle: Option<DockDragCaptureHandle>) {
        *self
            .dock_drag_capture_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Returns a cloned [`DockDragCaptureHandle`] for controlling Win32 `SetCapture` /
    /// `ReleaseCapture` and cancelling pending `450ms` long-press timers during Dock drags.
    pub fn dock_drag_capture_handle(&self) -> Option<DockDragCaptureHandle> {
        self.dock_drag_capture_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[inline]
    pub fn set_dock_drag_active(&self, active: bool) {
        self.dock_drag_active.store(active, Ordering::Release);
    }

    #[inline]
    pub fn is_dock_drag_active(&self) -> bool {
        self.dock_drag_active.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_dock_drag_click_suppressed(&self, suppressed: bool) {
        self.dock_drag_click_suppressed
            .store(suppressed, Ordering::Release);
    }

    #[inline]
    pub fn take_dock_drag_click_suppressed(&self) -> bool {
        self.dock_drag_click_suppressed
            .swap(false, Ordering::AcqRel)
    }

    /// Looks up a live [`DockAppEntry`] by stable `app_id` (exact match first, then case-insensitive)
    /// so click, context menu, and OLE drop targeting never rely on raw visual slot indices that
    /// shift while `leaving` tombstone slots animate out.
    pub fn find_dock_entry_by_app_id(&self, app_id: &str) -> Option<DockAppEntry> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        entries
            .iter()
            .find(|e| e.app_id == app_id)
            .or_else(|| {
                entries
                    .iter()
                    .find(|e| e.app_id.eq_ignore_ascii_case(app_id))
            })
            .cloned()
    }

    /// Commits a pinned Dock drag-reorder (`from_idx -> to_idx`) atomically via [`PinStore::move_pin`],
    /// updates in-memory `dock_entries` immediately, and triggers a `WindowTracker` reload.
    ///
    /// Returns `true` when the pin order changed and persisted to disk.
    pub fn reorder_pinned_dock_app(&self, from_idx: usize, to_idx: usize, _app_id: &str) -> bool {
        let result = {
            let mut store = self
                .pin_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.move_pin(from_idx, to_idx)
        };
        match result {
            Ok(true) => {
                let mut entries = self
                    .dock_entries
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                let pinned_len = entries.iter().take_while(|e| e.is_pinned).count();
                if from_idx < pinned_len && to_idx < pinned_len && from_idx != to_idx {
                    let moved = entries.remove(from_idx);
                    entries.insert(to_idx, moved);
                }
                drop(entries);
                self.sync_raw_apps_from_pins();
                self.request_tracker_refresh(true);
                true
            }
            Ok(false) => false,
            Err(err) => {
                eprintln!(
                    "[shell-app] PinStore::move_pin({from_idx}, {to_idx}) failed: {err}"
                );
                self.request_tracker_refresh(true);
                false
            }
        }
    }

    /// Commits a drag-out-above-Dock unpin atomically via [`PinStore::unpin_app`], updates
    /// in-memory `dock_entries` (removing non-running entries or transitioning running entries into
    /// the unpinned zone), pushes the updated live list to `DockState` for smooth `presence -> 0`
    /// collapse, and triggers a `WindowTracker` reload.
    ///
    /// Returns `true` when an entry was removed from persistent pinned storage.
    pub fn unpin_dock_app_from_drag(&self, app_id: &str) -> bool {
        let result = {
            let mut store = self
                .pin_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.unpin_app(app_id)
        };
        match result {
            Ok(true) => {
                if is_virtual_apps_launcher_id(app_id) {
                    self.show_apps_launcher.store(false, Ordering::Release);
                    if !self.is_headless
                        && let Ok(mut store) = self.settings_store.lock()
                        && let Err(err) = store.set_show_apps_launcher(false)
                    {
                        eprintln!(
                            "[shell-app] ShellSettingsStore::set_show_apps_launcher(false) failed: {err}"
                        );
                    }
                    self.record_self_settings_write();
                }
                let updated_entries = {
                    let mut entries = self
                        .dock_entries
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Some(pos) = entries
                        .iter()
                        .position(|e| e.app_id == app_id)
                        .or_else(|| {
                            entries
                                .iter()
                                .position(|e| e.app_id.eq_ignore_ascii_case(app_id))
                        })
                    {
                        let mut entry = entries.remove(pos);
                        if entry.is_running {
                            entry.is_pinned = false;
                            entries.push(entry);
                        }
                    }
                    entries.clone()
                };
                self.sync_raw_apps_from_pins();
                let cur_layout = self.current_dock_layout();
                let cfg = self.current_dock_layout_config(&updated_entries);
                let next_metrics_layout =
                    cur_layout.with_dock_scale_metrics_for_layout(updated_entries.len(), cfg);
                if next_metrics_layout.dock_scale_metrics != cur_layout.dock_scale_metrics
                    || next_metrics_layout.dock_layout_config != cur_layout.dock_layout_config
                {
                    self.update_active_dock_layout(
                        self.active_dock_monitor(),
                        next_metrics_layout,
                    );
                }
                let ui_items = self.build_dock_items_for_entries(&updated_entries);
                let live_hit = Arc::clone(&self.dock_live_hit);
                let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
                self.dock_handle.update(move |state, _| {
                    state.set_items(ui_items);
                    write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
                });
                self.wake_dock_surface();
                self.request_tracker_refresh(true);
                true
            }
            Ok(false) => false,
            Err(err) => {
                eprintln!("[shell-app] PinStore::unpin_app({app_id}) failed: {err}");
                self.request_tracker_refresh(true);
                false
            }
        }
    }

    /// Commits a running/recent Dock icon dropped into the pinned zone: inserts it into
    /// [`PinStore`] at live pinned slot `to_idx` (the same rank space as
    /// [`Self::reorder_pinned_dock_app`]), prunes it from Recents, and pushes the refreshed Dock.
    /// On any failure the Dock is re-pushed from persistent state so the drag preview never sticks.
    ///
    /// Returns `true` when a new pin was persisted.
    pub fn pin_dock_app_from_drag(&self, app_id: &str, to_idx: usize) -> bool {
        let shortcut = self.find_dock_entry_by_app_id(app_id).and_then(|entry| {
            let launch_path = entry.launch_path.clone().or(entry.exe_path.clone())?;
            Some(PinnedShortcut {
                app_id: entry.app_id,
                title: entry.title,
                exe_path: entry.exe_path,
                launch_path,
                profile_directory: None,
            })
        });
        let Some(shortcut) = shortcut else {
            shell_win32::log_warn(format!(
                "dock drag-to-pin skipped: no launch path for app_id='{app_id}'"
            ));
            self.rebuild_and_push_dock_items();
            return false;
        };
        let result = self
            .pin_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pin_app_at(shortcut, to_idx);
        let pinned = match result {
            Ok(changed) => changed,
            Err(err) => {
                eprintln!("[shell-app] PinStore::pin_app_at({app_id}, {to_idx}) failed: {err}");
                false
            }
        };
        if pinned {
            self.prune_recents_matching_pins();
            self.sync_raw_apps_from_pins();
        }
        self.rebuild_and_push_dock_items();
        self.request_tracker_refresh(true);
        pinned
    }

    /// Replaces the backing [`RecentAppStore`] (useful for temp-dir isolation in unit/integration tests).
    #[allow(dead_code)]
    pub fn set_recent_store(&self, store: RecentAppStore) {
        *self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
    }

    /// Replaces the backing [`IconOverrideStore`] (useful for temp-dir isolation in unit/integration tests).
    #[allow(dead_code)]
    pub fn set_icon_override_store(&self, store: IconOverrideStore) {
        *self
            .icon_override_store
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
    }

    /// Replaces the backing [`AppsRecentStore`] (useful for temp-dir isolation in unit/integration tests).
    #[allow(dead_code)]
    pub fn set_apps_recent_store(&self, store: AppsRecentStore) {
        *self
            .apps_recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
    }


    /// Returns the normalized lowercase set of currently pinned app IDs and launch paths so Apps
    /// Launcher tile badges stay synchronized with `PinStore`.
    #[allow(dead_code)]
    pub fn pinned_app_id_set(&self) -> HashSet<String> {
        let store = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
        let mut set = HashSet::new();
        for p in store.pins() {
            let id_key = p.app_id.trim().to_ascii_lowercase();
            if !id_key.is_empty() {
                set.insert(id_key);
            }
            let lp_key = p.launch_path.to_string_lossy().trim().to_ascii_lowercase();
            if !lp_key.is_empty() {
                set.insert(lp_key);
            }
        }
        set
    }

    /// Rebuilds the pinned prefix of `raw_tracker_apps` from `PinStore` so immediate pin/unpin
    /// edits reflect in `rebuild_and_push_dock_items` even before `WindowTracker` rescans.
    pub fn sync_raw_apps_from_pins(&self) {
        let pins = self
            .pin_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pins()
            .to_vec();
        let mut raw = self
            .raw_tracker_apps
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let old_by_id: HashMap<String, DockAppEntry> = raw
            .iter()
            .map(|e| (e.app_id.trim().to_ascii_lowercase(), e.clone()))
            .collect();
        let mut pinned_keys = HashSet::new();
        let mut next: Vec<DockAppEntry> = Vec::with_capacity(pins.len() + raw.len());
        for p in &pins {
            let key = p.app_id.trim().to_ascii_lowercase();
            pinned_keys.insert(key.clone());
            if let Some(mut existing) = old_by_id.get(&key).cloned() {
                existing.is_pinned = true;
                next.push(existing);
            } else {
                next.push(DockAppEntry {
                    app_id: p.app_id.clone(),
                    title: p.title.clone(),
                    exe_path: p.exe_path.clone(),
                    launch_path: Some(p.launch_path.clone()),
                    hwnds: Vec::new(),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_running: false,
                    is_active: false,
                    is_flashing: false,
                    unread_count: 0,
                    first_seen_seq: 0,
                });
            }
        }
        for e in raw.iter() {
            let key = e.app_id.trim().to_ascii_lowercase();
            if !pinned_keys.contains(&key) && e.is_running {
                let mut unpinned = e.clone();
                unpinned.is_pinned = false;
                next.push(unpinned);
            }
        }
        *raw = next;
    }

    /// Pins an application from the Apps Launcher context menu atomically into `PinStore`,
    /// prunes matching Recents, refreshes primary + secondary Docks, and leaves Apps Launcher open.
    #[allow(dead_code)]
    pub fn pin_app_from_apps_launcher(&self, pin: PinnedShortcut) -> bool {
        let changed = {
            let mut store = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
            store.pin_app(pin).unwrap_or(false)
        };
        if changed {
            self.prune_recents_matching_pins();
            self.sync_raw_apps_from_pins();
            self.rebuild_and_push_dock_items();
            self.request_tracker_refresh(true);
        }
        changed
    }

    /// Unpins an application from the Apps Launcher context menu atomically from `PinStore` and
    /// refreshes primary + secondary Docks live without closing Apps Launcher.
    #[allow(dead_code)]
    pub fn unpin_app_from_apps_launcher(
        &self,
        app_id: &str,
        launch_path: Option<&Path>,
    ) -> bool {
        let removed = {
            let mut store = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
            let mut did = store.unpin_app(app_id).unwrap_or(false);
            if !did
                && let Some(lp) = launch_path
                && let Some(matched_id) = store
                    .pins()
                    .iter()
                    .find(|p| p.launch_path.to_string_lossy().eq_ignore_ascii_case(&lp.to_string_lossy()))
                    .map(|p| p.app_id.clone())
            {
                did = store.unpin_app(&matched_id).unwrap_or(false);
            }
            did
        };
        if removed {
            self.sync_raw_apps_from_pins();
            self.rebuild_and_push_dock_items();
            self.request_tracker_refresh(true);
        }
        removed
    }

    #[inline]
    pub fn show_apps_launcher_enabled(&self) -> bool {
        self.show_apps_launcher.load(Ordering::Acquire)
    }

    /// Toggles the virtual `rune:apps` pinned Dock icon, updates `PinStore` & `settings.json`,
    /// and refreshes primary + secondary Docks immediately.
    pub fn set_show_apps_launcher(&self, enabled: bool) {
        self.show_apps_launcher.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_show_apps_launcher(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_show_apps_launcher failed: {err}");
        }
        self.record_self_settings_write();
        let locale = self.locale();
        let pin_changed = {
            let mut pins = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
            sync_apps_launcher_pin(&mut pins, enabled, locale)
        };
        if pin_changed {
            self.sync_raw_apps_from_pins();
            self.rebuild_and_push_dock_items();
            self.request_tracker_refresh(true);
        }
    }


    #[inline]
    pub fn show_recents_enabled(&self) -> bool {
        self.show_recents.load(Ordering::Acquire)
    }

    #[inline]
    pub fn downloads_stack_enabled(&self) -> bool {
        self.downloads_stack.load(Ordering::Acquire)
    }

    pub fn downloads_folder_override(&self) -> Option<String> {
        self.downloads_folder
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[inline]
    pub fn icon_tiles_enabled(&self) -> bool {
        self.icon_tiles.load(Ordering::Acquire)
    }

    #[inline]
    pub fn dock_icon_size_dip(&self) -> u32 {
        self.dock_icon_size_dip
            .load(Ordering::Acquire)
            .clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP)
    }

    #[inline]
    pub fn dock_magnify_percent(&self) -> u32 {
        self.dock_magnify_percent
            .load(Ordering::Acquire)
            .clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn use_dark_running_dots(&self) -> bool {
        self.use_dark_running_dots.load(Ordering::Acquire)
    }

    /// Builds the active three-zone [`DockLayoutConfig`] for `entries` and current Dock preferences.
    pub fn current_dock_layout_config(&self, entries: &[DockAppEntry]) -> DockLayoutConfig {
        let pinned_count = entries.iter().filter(|e| e.is_pinned).count();
        let trailing_utility_count = if self.downloads_stack_enabled() { 2 } else { 1 };
        DockLayoutConfig {
            base_icon_dip: self.dock_icon_size_dip() as f32,
            max_scale: (self.dock_magnify_percent() as f32) / 100.0,
            pinned_count,
            trailing_utility_count,
        }
        .normalized()
    }

    /// Builds [`DockItemState`] items honoring the live `icon_tiles`, [`IconOverrideStore`],
    /// and in-memory AppsLauncher `.lnk` / UWP catalog matching for running windows.
    pub fn build_dock_items_for_entries(&self, entries: &[DockAppEntry]) -> Vec<DockItemState> {
        let icon_tiles = self.icon_tiles_enabled();
        let catalog = self
            .spotlight_indexer
            .as_ref()
            .filter(|idx| idx.is_ready())
            .map(|idx| self.merged_launcher_catalog(idx.list_launcher_apps_snapshot()))
            .unwrap_or_default();
        let overrides = self
            .icon_override_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut items = self.icon_store.build_dock_items_with_options_and_catalog(
            entries,
            icon_tiles,
            Some(&overrides),
            &catalog,
        );
        let trays = self.tray_entries_snapshot();
        if !trays.is_empty() {
            for (entry, item) in entries.iter().zip(items.iter_mut()) {
                item.is_background_tray_resident =
                    Self::is_entry_background_tray_resident_with_trays(entry, &trays);
            }
        }
        items
    }

    /// Builds the live [`DownloadsStackViewState`] matching `downloads_stack` / `downloads_folder`
    /// and the current UI locale.
    pub fn build_current_downloads_stack_view(&self) -> DownloadsStackViewState {
        let enabled = self.downloads_stack_enabled();
        let folder = if enabled {
            let override_path = self.downloads_folder_override();
            resolve_downloads_folder(override_path.as_deref())
        } else {
            None
        };
        self.icon_store
            .build_downloads_stack_view(enabled, folder.as_deref(), self.locale())
    }

    /// Processes a raw `WindowTracker` app list (`[Pinned..., UnpinnedRunning...]`), records any
    /// newly quit unpinned apps into [`RecentAppStore`] when `show_recents` is enabled, and
    /// composes the three-zone Dock list (`Pinned` | `Recent (in-place promoted) + Running`) plus
    /// the list of non-running recent `app_id`s for `DockState::set_recent_app_ids`.
    pub fn process_tracker_apps_with_recents(
        &self,
        raw_apps: &[DockAppEntry],
    ) -> (Vec<DockAppEntry>, Vec<String>) {
        let current_unpinned_running: HashMap<String, DockAppEntry> = raw_apps
            .iter()
            .filter(|e| !e.is_pinned && e.is_running)
            .map(|e| (e.app_id.trim().to_ascii_lowercase(), e.clone()))
            .collect();

        let newly_quit: Vec<DockAppEntry> = {
            let mut prev = self
                .prev_unpinned_running
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let quit: Vec<DockAppEntry> = prev
                .iter()
                .filter(|(key, _)| !current_unpinned_running.contains_key(*key))
                .map(|(_, entry)| entry.clone())
                .collect();
            *prev = current_unpinned_running;
            quit
        };

        if !newly_quit.is_empty() && self.show_recents_enabled() {
            let pins_snapshot = self
                .pin_store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pins()
                .to_vec();
            let mut rstore = self
                .recent_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for entry in newly_quit {
                if entry.launch_path.is_none() && entry.exe_path.is_none() {
                    continue;
                }
                let record = RecentAppRecord {
                    app_id: entry.app_id,
                    title: entry.title,
                    exe_path: entry.exe_path,
                    launch_path: entry.launch_path,
                };
                if let Err(err) = rstore.record_quit(record, &pins_snapshot) {
                    eprintln!("[shell-app] RecentAppStore::record_quit failed: {err}");
                }
            }
        }

        {
            let mut raw_guard = self
                .raw_tracker_apps
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *raw_guard = raw_apps.to_vec();
        }

        self.compose_dock_entries_with_recents(raw_apps)
    }

    /// Composes effective Dock app entries from raw `WindowTracker` entries and persisted
    /// [`RecentAppStore`] entries:
    /// - Pinned slots stay invariant at `0..pinned_count`.
    /// - When `show_recents` is enabled, up to 3 non-pinned recent apps sit immediately after
    ///   pinned slots; if a recent app is currently running, its live [`DockAppEntry`] occupies
    ///   that exact recent slot in place (zero slot jump, zero duplicate).
    /// - Remaining unpinned running apps follow in their exact monotonic `first_seen_seq` order.
    pub fn compose_dock_entries_with_recents(
        &self,
        raw_apps: &[DockAppEntry],
    ) -> (Vec<DockAppEntry>, Vec<String>) {
        if !self.show_recents_enabled() {
            return (raw_apps.to_vec(), Vec::new());
        }
        let recents: Vec<RecentAppRecord> = self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recents()
            .iter()
            .take(MAX_RECENT_APPS)
            .cloned()
            .collect();
        if recents.is_empty() {
            return (raw_apps.to_vec(), Vec::new());
        }

        let norm_id = |s: &str| s.trim().to_ascii_lowercase();
        let norm_exe = |p: Option<&Path>| {
            p.map(|path| path.to_string_lossy().trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
        };

        let mut pinned_entries: Vec<DockAppEntry> = Vec::new();
        let mut unpinned_running: Vec<DockAppEntry> = Vec::new();
        for app in raw_apps {
            if app.is_pinned {
                pinned_entries.push(app.clone());
            } else {
                unpinned_running.push(app.clone());
            }
        }

        let mut consumed = vec![false; unpinned_running.len()];
        let mut zone2: Vec<DockAppEntry> = Vec::with_capacity(recents.len() + unpinned_running.len());
        let mut non_running_recent_ids: Vec<String> = Vec::new();

        for rec in recents {
            let rec_id = norm_id(&rec.app_id);
            if rec_id.is_empty() {
                continue;
            }
            let rec_exe = norm_exe(rec.exe_path.as_deref());
            let already_pinned = pinned_entries.iter().any(|pe| {
                norm_id(&pe.app_id) == rec_id
                    || (!rec_id.contains("::profile=")
                        && rec_exe.is_some()
                        && norm_exe(pe.exe_path.as_deref()) == rec_exe)
            });
            if already_pinned {
                continue;
            }

            if let Some(pos) = unpinned_running.iter().enumerate().find_map(|(i, running)| {
                if consumed[i] {
                    return None;
                }
                let id_hit = norm_id(&running.app_id) == rec_id;
                let exe_hit = !rec_id.contains("::profile=")
                    && rec_exe.is_some()
                    && norm_exe(running.exe_path.as_deref()) == rec_exe;
                (id_hit || exe_hit).then_some(i)
            }) {
                consumed[pos] = true;
                zone2.push(unpinned_running[pos].clone());
            } else {
                non_running_recent_ids.push(rec.app_id.clone());
                zone2.push(DockAppEntry {
                    app_id: rec.app_id,
                    title: rec.title,
                    exe_path: rec.exe_path,
                    launch_path: rec.launch_path,
                    hwnds: Vec::new(),
                    windows: Vec::new(),
                    is_pinned: false,
                    is_running: false,
                    is_active: false,
                    is_flashing: false,
                    unread_count: 0,
                    first_seen_seq: 0,
                });
            }
        }

        for (i, app) in unpinned_running.into_iter().enumerate() {
            if !consumed[i] {
                zone2.push(app);
            }
        }

        pinned_entries.extend(zone2);
        (pinned_entries, non_running_recent_ids)
    }

    /// Returns `true` if `app_id` is currently displayed as a non-running Recent App slot.
    pub fn is_recent_non_running_app(&self, app_id: &str) -> bool {
        if !self.show_recents_enabled() {
            return false;
        }
        let target = app_id.trim().to_ascii_lowercase();
        if target.is_empty() {
            return false;
        }
        let in_recents = self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recents()
            .iter()
            .any(|r| r.app_id.trim().to_ascii_lowercase() == target);
        if !in_recents {
            return false;
        }
        self.find_dock_entry_by_app_id(app_id)
            .is_some_and(|e| !e.is_pinned && !e.is_running)
    }

    /// Removes `app_id` from [`RecentAppStore`] atomically and refreshes the Dock immediately.
    pub fn remove_recent_app(&self, app_id: &str) -> bool {
        let removed = {
            let mut store = self
                .recent_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match store.remove(app_id) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("[shell-app] RecentAppStore::remove({app_id}) failed: {err}");
                    false
                }
            }
        };
        if removed {
            self.rebuild_and_push_dock_items();
        }
        removed
    }

    /// Removes any recent entries matching currently pinned apps (called after `PinStore::pin_app`).
    pub fn prune_recents_matching_pins(&self) {
        let pins = self
            .pin_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pins()
            .to_vec();
        let mut store = self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Err(err) = store.prune_pinned(&pins) {
            eprintln!("[shell-app] RecentAppStore::prune_pinned failed: {err}");
        }
    }

    /// Returns `true` if `app_id` has an active custom icon override in [`IconOverrideStore`].
    pub fn has_custom_icon_override(&self, app_id: &str) -> bool {
        self.icon_override_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(app_id)
    }

    /// Persists a user-selected custom icon override for `app_id`, invalidates the cached Dock
    /// texture, and hot-reloads the Dock icon immediately.
    pub fn apply_custom_icon_override(&self, app_id: &str, icon_path: PathBuf) -> bool {
        let changed = {
            let mut store = self
                .icon_override_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match store.set_override(app_id, icon_path) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("[shell-app] IconOverrideStore::set_override({app_id}) failed: {err}");
                    return false;
                }
            }
        };
        self.icon_store.invalidate_dock_icon(app_id);
        self.rebuild_and_push_dock_items();
        changed || self.has_custom_icon_override(app_id)
    }

    /// Removes any persisted custom icon override for `app_id`, invalidates the cached texture,
    /// and restores the default extracted Dock icon immediately.
    pub fn reset_custom_icon_override(&self, app_id: &str) -> bool {
        let removed = {
            let mut store = self
                .icon_override_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match store.remove_override(app_id) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!(
                        "[shell-app] IconOverrideStore::remove_override({app_id}) failed: {err}"
                    );
                    false
                }
            }
        };
        if removed {
            self.icon_store.invalidate_dock_icon(app_id);
            self.rebuild_and_push_dock_items();
        }
        removed
    }

    /// Toggles Recent Apps display, persists to `settings.json`, and updates the Dock immediately.
    pub fn set_show_recents(&self, enabled: bool) {
        self.show_recents.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_show_recents(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_show_recents failed: {err}");
        }
        self.record_self_settings_write();
        self.rebuild_and_push_dock_items();
    }

    /// Toggles Downloads Stack visibility left of Recycle Bin, persists to `settings.json`, and
    /// updates layout / `DockState` immediately.
    pub fn set_downloads_stack_enabled(&self, enabled: bool) {
        self.downloads_stack.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_downloads_stack(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_downloads_stack failed: {err}");
        }
        self.record_self_settings_write();
        self.apply_dock_layout_preferences_now();
    }

    /// Toggles offline `n = 4.0` squircle icon tile normalization, persists to `settings.json`,
    /// invalidates all cached Dock icon textures, and hot-reloads them immediately.
    pub fn set_icon_tiles_enabled(&self, enabled: bool) {
        let prev = self.icon_tiles.swap(enabled, Ordering::AcqRel);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_icon_tiles(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_icon_tiles failed: {err}");
        }
        self.record_self_settings_write();
        if prev != enabled {
            self.icon_store.invalidate_all_dock_icons();
            self.rebuild_and_push_dock_items();
        }
    }

    /// Updates configured resting Dock icon size (`32..=72 DIP`), persists to `settings.json`, and
    /// reconfigures `ShellWindowLayout`, `DockState`, `HostBackdropController`, and hit regions live.
    pub fn set_dock_icon_size_dip(&self, size_dip: u32) {
        let clamped = size_dip.clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP);
        self.dock_icon_size_dip.store(clamped, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_icon_size_dip(clamped)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_icon_size_dip failed: {err}");
        }
        self.record_self_settings_write();
        self.apply_dock_layout_preferences_now();
    }

    /// Updates configured Dock hover magnification (`100..=200%`), persists to `settings.json`, and
    /// reconfigures `ShellWindowLayout` and `DockState` live.
    pub fn set_dock_magnify_percent(&self, percent: u32) {
        let clamped = percent.clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT);
        self.dock_magnify_percent.store(clamped, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_magnify_percent(clamped)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_magnify_percent failed: {err}");
        }
        self.record_self_settings_write();
        self.apply_dock_layout_preferences_now();
    }

    /// Applies an externally hot-reloaded [`ShellSettings`] v4 snapshot immediately across
    /// `ShellRuntime`, `ShellWindowLayout`, `UiIconStore`, and `DockState`.
    pub fn apply_live_dock_settings_from_struct(&self, settings: &ShellSettings) {
        let norm = settings.clone().normalized();
        let prev_tiles = self.icon_tiles.swap(norm.icon_tiles, Ordering::AcqRel);
        let prev_recents = self.show_recents.swap(norm.show_recents, Ordering::AcqRel);
        let prev_dl = self
            .downloads_stack
            .swap(norm.downloads_stack, Ordering::AcqRel);
        let prev_folder = {
            let mut guard = self
                .downloads_folder
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let prev = guard.clone();
            *guard = norm.downloads_folder.clone();
            prev
        };
        let prev_size = self
            .dock_icon_size_dip
            .swap(norm.dock_icon_size_dip, Ordering::AcqRel);
        let prev_mag = self
            .dock_magnify_percent
            .swap(norm.dock_magnify_percent, Ordering::AcqRel);
        let prev_apps_pin = self
            .show_apps_launcher
            .swap(norm.show_apps_launcher, Ordering::AcqRel);
        let prev_separate_spaces = self
            .separate_spaces
            .swap(norm.separate_spaces, Ordering::AcqRel);
        let prev_dock_pos = {
            let mut guard = self
                .dock_position
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let prev = *guard;
            *guard = norm.dock_position;
            prev
        };
        self.dock_auto_hide_enabled
            .store(norm.dock_auto_hide, Ordering::Release);
        self.dodge_maximized_enabled
            .store(norm.dodge_maximized, Ordering::Release);
        self.genie_enabled
            .store(norm.genie_enabled, Ordering::Release);
        self.recompute_window_animations_disabled();

        if prev_apps_pin != norm.show_apps_launcher {
            let locale = self.locale();
            let pin_changed = {
                let mut pins = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
                sync_apps_launcher_pin(&mut pins, norm.show_apps_launcher, locale)
            };
            if pin_changed {
                self.sync_raw_apps_from_pins();
                self.request_tracker_refresh(true);
            }
        }
        if prev_tiles != norm.icon_tiles {
            self.icon_store.invalidate_all_dock_icons();
        }
        if prev_tiles != norm.icon_tiles
            || prev_recents != norm.show_recents
            || prev_apps_pin != norm.show_apps_launcher
        {
            self.rebuild_and_push_dock_items();
        }
        if prev_dl != norm.downloads_stack
            || prev_folder != norm.downloads_folder
            || prev_size != norm.dock_icon_size_dip
            || prev_mag != norm.dock_magnify_percent
        {
            self.apply_dock_layout_preferences_now();
        }
        if prev_separate_spaces != norm.separate_spaces || prev_dock_pos != norm.dock_position {
            self.mark_display_dirty();
            self.schedule_multi_monitor_reconcile_immediate();
        }
    }

    /// Recomputes `ShellWindowLayout` for the current `DockLayoutConfig` (size, magnification,
    /// Downloads Stack, pinned divider), reconfigures the Dock HWND & `HostBackdrop` on the UI
    /// thread if size changed (synchronously in headless unit tests), and pushes updated
    /// sizing/Downloads Stack state into `DockState`.
    pub fn apply_dock_layout_preferences_now(&self) {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let cfg = self.current_dock_layout_config(&entries);
        let cur_layout = self.current_dock_layout();
        let next_layout = cur_layout.with_dock_layout_config(entries.len(), cfg);
        let window_changed = next_layout.dock_size_px != cur_layout.dock_size_px
            || next_layout.dock_pos_px != cur_layout.dock_pos_px;
        self.update_active_dock_layout(self.active_dock_monitor(), next_layout);
        let reconfigure_cb = if window_changed {
            self.dock_layout_reconfigure_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .cloned()
        } else {
            None
        };
        if self.is_headless
            && let Some(ref cb) = reconfigure_cb
        {
            cb(next_layout);
        }
        let ui_reconfigure_cb = if self.is_headless {
            None
        } else {
            reconfigure_cb
        };

        let dl_view = self.build_current_downloads_stack_view();
        let base_icon_dip = cfg.base_icon_dip;
        let max_scale = cfg.max_scale;
        let mw = next_layout.monitor_width_dip();
        let (dw, dh) = next_layout.dock_size_dip;
        let live_hit = Arc::clone(&self.dock_live_hit);
        let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
        self.dock_handle.update(move |state, _| {
            state.set_monitor_width_dip(mw);
            state.set_base_icon_size_dip(base_icon_dip);
            state.set_max_scale(max_scale);
            state.set_downloads_stack(dl_view);
            state.set_window_size(dw, dh);
            write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
        });
        if let Some(cb) = ui_reconfigure_cb {
            cb(next_layout);
        }
        self.wake_dock_surface();
    }

    /// Recomposes Dock entries from cached `raw_tracker_apps` + `RecentAppStore`, rebuilds icons
    /// honoring `icon_tiles` and `IconOverrideStore`, updates layout metrics, and pushes to `DockState`
    /// (executing any HWND / `HostBackdrop` resize on the UI thread in live mode to avoid cross-thread
    /// `SetWindowPos` AB-BA deadlocks and MTA DirectComposition calls).
    pub fn rebuild_and_push_dock_items(&self) {
        let raw_apps = self
            .raw_tracker_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (composed, recent_ids) = self.compose_dock_entries_with_recents(&raw_apps);
        let fg = self.active_foreground_hwnd.load(Ordering::Acquire);
        let mut annotated = composed;
        self.annotate_dock_unread_counts(&mut annotated, fg);
        {
            let mut guard = self
                .dock_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = annotated.clone();
        }

        let cfg = self.current_dock_layout_config(&annotated);
        let cur_layout = self.current_dock_layout();
        let resized = cur_layout.resize_dock_for_layout_if_needed(annotated.len(), cfg);
        let (active_layout, ui_reconfigure_cb) = if let Some(next_layout) = resized {
            self.update_active_dock_layout(self.active_dock_monitor(), next_layout);
            let cb = self
                .dock_layout_reconfigure_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .cloned();
            if self.is_headless
                && let Some(ref cb) = cb
            {
                cb(next_layout);
            }
            (next_layout, if self.is_headless { None } else { cb })
        } else {
            let next_metrics = cur_layout.with_dock_scale_metrics_for_layout(annotated.len(), cfg);
            if next_metrics.dock_scale_metrics != cur_layout.dock_scale_metrics
                || next_metrics.dock_layout_config != cur_layout.dock_layout_config
            {
                self.update_active_dock_layout(self.active_dock_monitor(), next_metrics);
            }
            (next_metrics, None)
        };

        let ui_items = self.build_dock_items_for_entries(&annotated);
        let mw = active_layout.monitor_width_dip();
        let (dw, dh) = active_layout.dock_size_dip;
        let live_hit = Arc::clone(&self.dock_live_hit);
        let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
        self.dock_handle.update(move |state, _| {
            state.set_monitor_width_dip(mw);
            state.set_window_size(dw, dh);
            state.set_recent_app_ids(recent_ids);
            state.set_items(ui_items);
            write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
        });
        if let Some(cb) = ui_reconfigure_cb {
            cb(active_layout);
        }
        self.wake_dock_surface();
    }

    /// Applies wallpaper bottom-strip luminance `mean_luma` via `> 0.53` / `<= 0.45` hysteresis,
    /// updates `use_dark_running_dots`, and pushes into the singleton `DockState`.
    pub fn update_running_dot_contrast_for_luma(&self, mean_luma: f32) -> bool {
        let prev = self.use_dark_running_dots.load(Ordering::Acquire);
        let next = next_dark_running_dots_for_luma(prev, mean_luma);
        self.use_dark_running_dots.store(next, Ordering::Release);
        self.dock_handle.update_if(move |state, _| {
            let before = state.use_dark_running_dots;
            let after = state.update_running_dot_contrast_for_luma(mean_luma);
            before != after
        });
        if prev != next {
            self.wake_dock_surface();
        }
        next
    }


    /// Temporarily peeks an auto-hidden Dock for `duration_ms` (e.g. `5500 ms` on `HSHELL_FLASH`).
    #[allow(dead_code)]
    pub fn peek_dock_for_ms(&self, duration_ms: u64) {
        self.peek_dock_for_ms_at(monotonic_now_ms(), duration_ms);
    }

    /// Deterministic timestamped variant of [`Self::peek_dock_for_ms`] for unit tests.
    pub fn peek_dock_for_ms_at(&self, now_ms: u64, duration_ms: u64) {
        let deadline = now_ms.saturating_add(duration_ms).max(1);
        let mut prev = self.dock_attention_peek_until_ms.load(Ordering::Acquire);
        while deadline > prev {
            match self.dock_attention_peek_until_ms.compare_exchange_weak(
                prev,
                deadline,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => prev = actual,
            }
        }
    }

    /// Returns `true` while a temporary attention-bounce peek window is still active at `now_ms`.
    #[inline]
    #[allow(dead_code)]
    pub fn is_dock_attention_peek_active(&self, now_ms: u64) -> bool {
        let until = self.dock_attention_peek_until_ms.load(Ordering::Acquire);
        until != 0 && now_ms < until
    }

    /// Handles an incoming exact `HSHELL_FLASH` (`0x8006`) event with `5.0 s` per-app debounce,
    /// fullscreen / foreground / `Reduce Motion` suppression, and single-icon `580 ms` attention
    /// bounce (when hidden, only the flashing icon hops above the bottom edge without popping the Dock pill).
    pub fn handle_window_flash_event(&self, ev: &WindowFlashEvent) -> bool {
        self.handle_window_flash_event_at(ev, monotonic_now_ms())
    }

    /// Deterministic timestamped variant of [`Self::handle_window_flash_event`] for unit tests.
    pub fn handle_window_flash_event_at(&self, ev: &WindowFlashEvent, now_ms: u64) -> bool {
        if self.effective_reduce_motion() || self.fullscreen_active.load(Ordering::Acquire) {
            return false;
        }
        let target_entry = {
            let entries = self
                .dock_entries
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(ref id) = ev.app_id {
                entries
                    .iter()
                    .find(|e| e.app_id == *id || e.app_id.eq_ignore_ascii_case(id))
                    .cloned()
            } else if ev.hwnd != 0 {
                entries
                    .iter()
                    .find(|e| {
                        e.hwnds.contains(&ev.hwnd) || e.windows.iter().any(|w| w.hwnd == ev.hwnd)
                    })
                    .cloned()
            } else {
                None
            }
        };
        let Some(entry) = target_entry else {
            return false;
        };
        if entry.is_active
            || (ev.hwnd != 0 && self.active_foreground_hwnd.load(Ordering::Acquire) == ev.hwnd)
        {
            return false;
        }

        let key = entry.app_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return false;
        }
        {
            let mut debounce = self
                .flash_debounce_ms
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(&last_ms) = debounce.get(&key)
                && now_ms.saturating_sub(last_ms) < FLASH_ATTENTION_DEBOUNCE_MS
            {
                return false;
            }
            debounce.insert(key, now_ms);
        }

        let app_id_ui = entry.app_id.clone();
        self.dock_handle.update(move |state, _| {
            let _ = state.start_attention_bounce_for_app(&app_id_ui);
        });
        self.wake_dock_surface();
        true
    }

    /// Cancels any active/pending Dock drag cleanly (e.g. on `Escape` or fullscreen hide),
    /// releasing pointer capture and restoring pre-drag order with zero `dock_pins.json` writes.
    pub fn cancel_active_dock_drag(&self) {
        self.clear_dock_press_snapshot();
        self.set_dock_drag_active(false);
        self.set_dock_drag_click_suppressed(false);
        if let Some(handle) = self.dock_drag_capture_handle() {
            let _ = handle.set_pointer_drag_capture(false);
        }
        let live_hit = Arc::clone(&self.dock_live_hit);
        let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
        self.dock_handle.update(move |state, _| {
            state.cancel_drag();
            write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
        });
        self.wake_dock_surface();
    }

    /// Mirrors live (non-leaving) slot anchors and resting pill height from `DockState` so
    /// synchronous hit-testing (COM `IDropTarget::DragOver` / `Drop`) stays immune to `leaving`
    /// tombstones and auto-shrink geometry.
    pub fn sync_dock_live_hit_snapshot(&self, state: &DockState) {
        write_dock_live_hit_snapshot(&self.dock_live_hit, &self.dock_pill_height_dip_bits, state);
    }

    /// Marks `app_id` as waiting for its first visible window so `WindowTracker` stops its Dock
    /// launch bounce immediately once a window appears.
    pub fn mark_app_launch_bouncing(&self, app_id: &str, bouncing: bool) {
        let key = app_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        let mut guard = self
            .pending_bounce_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if bouncing {
            guard.insert(key);
        } else {
            guard.remove(&key);
        }
    }

    /// Updates MRU window tracking from `snap` and returns any bouncing Dock indices whose app now
    /// has a visible window so `DockState::stop_bounce(idx)` can complete smoothly.
    #[allow(dead_code)]
    pub fn reconcile_dock_snapshot(&self, snap: &DockSnapshot) -> Vec<usize> {
        self.record_visible_main_windows_from_snapshot(snap);
        if let Ok(mut tracker) = self.window_seq_tracker.lock() {
            tracker.observe_snapshot(snap);
        }
        let mut stop_indices = Vec::new();
        let mut guard = self
            .pending_bounce_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            return stop_indices;
        }
        for (idx, app) in snap.apps.iter().enumerate() {
            let key = app.app_id.trim().to_ascii_lowercase();
            let has_visible = app.is_running
                && (!app.windows.is_empty() || !app.hwnds.is_empty())
                && (app.windows.is_empty() || app.windows.iter().any(|w| !w.is_minimized));
            if has_visible && guard.remove(&key) {
                stop_indices.push(idx);
            }
        }
        stop_indices
    }

    /// Tombstone-safe variant of [`Self::reconcile_dock_snapshot`] returning stable `app_id`s so
    /// callers resolve live visual indices via `DockState::find_live_app_index(&app_id)`.
    pub fn reconcile_dock_snapshot_app_ids(&self, snap: &DockSnapshot) -> Vec<String> {
        self.record_visible_main_windows_from_snapshot(snap);
        if let Ok(mut tracker) = self.window_seq_tracker.lock() {
            tracker.observe_snapshot(snap);
        }
        let mut stop_app_ids = Vec::new();
        let mut guard = self
            .pending_bounce_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            return stop_app_ids;
        }
        for app in &snap.apps {
            let key = app.app_id.trim().to_ascii_lowercase();
            let has_visible = app.is_running
                && (!app.windows.is_empty() || !app.hwnds.is_empty())
                && (app.windows.is_empty() || app.windows.iter().any(|w| !w.is_minimized));
            if has_visible && guard.remove(&key) {
                stop_app_ids.push(app.app_id.clone());
            }
        }
        stop_app_ids
    }

    /// Returns a cloned snapshot of all current live tray entries without holding the `RwLock`.
    pub fn tray_entries_snapshot(&self) -> Vec<shell_win32::TrayIconEntry> {
        self.tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Looks up the most recently verified visible main window `(hwnd, pid)` matching `keys`.
    pub fn lookup_last_known_main_window(
        &self,
        keys: &[String],
    ) -> Option<crate::os_services::app_activator::MainWindowRecord> {
        self.last_known_main_windows
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .lookup(keys)
    }

    /// Evicts any cached `last_known_main_windows` entries referring to destroyed `hwnd`.
    pub fn invalidate_last_known_main_window(&self, hwnd: isize) {
        self.last_known_main_windows
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .invalidate_hwnd(hwnd);
    }

    /// Attempts to acquire the `2.5 s` cold-start single-flight lock for `keys`.
    pub fn try_acquire_pending_launch(&self, keys: &[String], now: Instant) -> bool {
        self.pending_launch_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_acquire_any(keys, now)
    }

    /// Snapshots active cold-start debounce keys matching `keys` without holding the lock across Win32 calls.
    pub fn snapshot_pending_launch_for_keys(
        &self,
        keys: &[String],
        now: Instant,
    ) -> crate::os_services::app_activator::PendingLaunchGuard {
        self.pending_launch_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot_for_keys(keys, now)
    }

    /// Releases any cold-start debounce entries matching `keys` early once the window appears.
    pub fn clear_pending_launch_keys(&self, keys: &[String]) {
        self.pending_launch_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_keys(keys);
    }

    /// Snapshots all canonical identity keys known to pop a native tray menu on left-click.
    pub fn snapshot_tray_single_click_hijacked(&self) -> HashSet<String> {
        self.tray_single_click_hijacked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Marks `keys` as having triggered a native popup menu on single left-click so later
    /// wake attempts escalate straight to double-click without re-triggering the menu.
    pub fn mark_tray_single_click_hijacked(&self, keys: &[String]) {
        let mut guard = self
            .tray_single_click_hijacked
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for k in keys {
            if !k.is_empty() {
                guard.insert(k.clone());
            }
        }
    }

    /// Enforces `300 ms` scroll-wheel middle-click debounce before spawning a new instance.
    pub fn accept_middle_click_for_app(&self, keys: &[String], now: Instant) -> bool {
        self.middle_click_debounce
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_accept(keys, now)
    }

    /// Pure check for whether `entry` is a pinned app with 0 open desktop windows whose process
    /// currently exposes a visible live tray icon inside `tray_entries`.
    pub fn is_entry_background_tray_resident_with_trays(
        entry: &DockAppEntry,
        tray_entries: &[shell_win32::TrayIconEntry],
    ) -> bool {
        if !entry.is_pinned
            || entry.is_running
            || !entry.windows.is_empty()
            || is_virtual_apps_launcher_id(&entry.app_id)
            || tray_entries.is_empty()
        {
            return false;
        }
        let spec = crate::os_services::app_activator::AppTargetSpec::from_dock_fields(
            entry.app_id.clone(),
            entry.title.clone(),
            entry.exe_path.clone(),
            entry.launch_path.clone(),
            None,
        );
        crate::os_services::app_activator::entry_matches_live_tray_icon(&spec, tray_entries)
    }

    /// Returns `true` when `entry` is currently running solely in the system tray / background.
    pub fn is_entry_background_tray_resident(&self, entry: &DockAppEntry) -> bool {
        if !entry.is_pinned
            || entry.is_running
            || !entry.windows.is_empty()
            || is_virtual_apps_launcher_id(&entry.app_id)
        {
            return false;
        }
        let trays = self.tray_entries_snapshot();
        Self::is_entry_background_tray_resident_with_trays(entry, &trays)
    }

    /// Snapshots canonical lowercase `app_id`s of all pinned non-running Dock slots currently
    /// backed by a live tray icon (locks `dock_entries` and `tray_entries` sequentially, never nested).
    pub fn pinned_background_resident_app_ids(&self) -> Vec<String> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let trays = self.tray_entries_snapshot();
        if trays.is_empty() {
            return Vec::new();
        }
        entries
            .iter()
            .filter(|e| Self::is_entry_background_tray_resident_with_trays(e, &trays))
            .map(|e| e.app_id.trim().to_ascii_lowercase())
            .collect()
    }

    /// Updates `last_known_main_windows` with verified visible main windows and clears cold-start
    /// debounce locks once an application's window renders on screen.
    pub fn record_visible_main_windows_from_snapshot(&self, snap: &DockSnapshot) {
        use crate::os_services::app_activator::{
            AppTargetSpec, is_verified_main_window_hwnd, target_lookup_keys,
        };

        let mut verified_records: Vec<(Vec<String>, isize, u32)> = Vec::new();
        let mut keys_to_clear: Vec<String> = Vec::new();

        for app in &snap.apps {
            let spec = AppTargetSpec {
                app_id: app.app_id.clone(),
                title: app.title.clone(),
                exe_path: app.exe_path.clone(),
                launch_path: app
                    .launch_path
                    .as_deref()
                    .filter(|p| {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                    })
                    .map(Path::to_path_buf),
                ..Default::default()
            };
            let keys = target_lookup_keys(&spec);
            if keys.is_empty() {
                continue;
            }
            let has_visible = app.is_running
                && (!app.windows.is_empty() || !app.hwnds.is_empty())
                && (app.windows.is_empty() || app.windows.iter().any(|w| !w.is_minimized));
            if !has_visible {
                continue;
            }
            keys_to_clear.extend(keys.iter().cloned());

            let candidate_hwnds: Vec<isize> = if !app.windows.is_empty() {
                app.windows
                    .iter()
                    .filter(|w| !w.is_minimized && w.hwnd != 0)
                    .map(|w| w.hwnd)
                    .collect()
            } else {
                app.hwnds.iter().copied().filter(|&h| h != 0).collect()
            };

            let mut recorded = None;
            for hwnd in candidate_hwnds {
                if self.is_headless {
                    recorded = Some((hwnd, 1));
                    break;
                } else if let Some(pid) = is_verified_main_window_hwnd(hwnd) {
                    recorded = Some((hwnd, pid));
                    break;
                }
            }
            if let Some((hwnd, pid)) = recorded {
                verified_records.push((keys, hwnd, pid));
            }
        }

        if !keys_to_clear.is_empty() {
            self.clear_pending_launch_keys(&keys_to_clear);
        }
        if !verified_records.is_empty() {
            let mut memory = self
                .last_known_main_windows
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for (keys, hwnd, pid) in verified_records {
                memory.record_visible_main_window(&keys, hwnd, pid);
            }
        }
    }

    /// Captures foreground window/app ownership synchronously at `WM_LBUTTONDOWN` (`PointerDown`)
    /// on the Dock surface so `WM_LBUTTONUP` click execution never re-queries a drifted
    /// `GetForegroundWindow()`.
    pub fn capture_dock_press_snapshot(&self, client_x_dip: f32, client_y_dip: f32) {
        let fg_hwnd = get_foreground_info().hwnd;
        let pressed_app_id = match self.hit_test_dock_slot_dip(client_x_dip, client_y_dip) {
            Some(DockSlotHit::App { entry, .. }) => Some(entry.app_id),
            _ => None,
        };
        let _ = self.capture_dock_press_snapshot_with_fg(fg_hwnd, pressed_app_id, Instant::now());
    }

    /// Deterministic testable variant of [`Self::capture_dock_press_snapshot`] accepting an explicit
    /// foreground `HWND`, optional pressed `app_id`, and timestamp.
    pub fn capture_dock_press_snapshot_with_fg(
        &self,
        fg_hwnd: isize,
        pressed_app_id: Option<String>,
        now: Instant,
    ) -> DockPressSnapshot {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let fg_app_id = if fg_hwnd != 0 {
            entries
                .iter()
                .find(|e| e.hwnds.contains(&fg_hwnd) || e.windows.iter().any(|w| w.hwnd == fg_hwnd))
                .map(|e| e.app_id.clone())
        } else {
            None
        };
        let active_app_ids: HashSet<String> = entries
            .iter()
            .filter(|e| e.is_active)
            .map(|e| e.app_id.clone())
            .collect();
        let remembered_dock_fg = self
            .last_dock_activated_app
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let snap = DockPressSnapshot {
            fg_hwnd,
            fg_app_id,
            pressed_app_id,
            active_app_ids,
            remembered_dock_fg,
            captured_at: now,
            released_at: None,
        };
        *self
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(snap.clone());
        snap
    }

    /// Stamps `WM_LBUTTONUP` (`PointerUp`) release time on any pending [`DockPressSnapshot`] so
    /// Rune's synchronous `on_press_tx` can consume it within [`DOCK_PRESS_RELEASE_GRACE`] while
    /// orphaned releases (pointer released off-icon) expire automatically.
    pub fn mark_dock_press_released(&self) {
        self.mark_dock_press_released_at(Instant::now());
    }

    /// Deterministic testable variant of [`Self::mark_dock_press_released`].
    pub fn mark_dock_press_released_at(&self, now: Instant) {
        if let Some(ref mut snap) = *self
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            snap.released_at = Some(now);
        }
    }

    /// Discards any pending [`DockPressSnapshot`] (called on drag-reorder, drag-cancel,
    /// long-press context menu, or right-click).
    pub fn clear_dock_press_snapshot(&self) {
        *self
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Atomically consumes any non-expired [`DockPressSnapshot`] captured at `PointerDown`.
    pub fn take_dock_press_snapshot(&self) -> Option<DockPressSnapshot> {
        self.take_dock_press_snapshot_at(Instant::now())
    }

    /// Deterministic testable variant of [`Self::take_dock_press_snapshot`].
    pub fn take_dock_press_snapshot_at(&self, now: Instant) -> Option<DockPressSnapshot> {
        self.pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .filter(|snap| snap.is_valid_at(now))
    }

    /// Builds a complete [`DockClickInput`] for `app_id` with live MRU sequences, hidden HWNDs,
    /// `previous_app_windows`, `other_apps_windows`, and `modifiers`.
    pub fn build_dock_click_input(
        &self,
        app_id: &str,
        modifiers: DockModifiers,
    ) -> Option<(usize, DockClickInput)> {
        self.build_dock_click_input_with_press_snapshot(app_id, modifiers, None)
    }

    /// Builds a complete [`DockClickInput`] for `app_id`, honoring `press_snapshot` captured at
    /// `PointerDown` (`WM_LBUTTONDOWN`) so mid-click focus drift before `WM_LBUTTONUP` never
    /// flips foreground minimize vs. background activate decisions.
    pub fn build_dock_click_input_with_press_snapshot(
        &self,
        app_id: &str,
        modifiers: DockModifiers,
        press_snapshot: Option<&DockPressSnapshot>,
    ) -> Option<(usize, DockClickInput)> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (slot_idx, entry) = entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.app_id == app_id)?;

        let tracker = self
            .window_seq_tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let build_infos = |app: &DockAppEntry| -> Vec<DockWindowInfo> {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for w in &app.windows {
                seen.insert(w.hwnd);
                let live_min = if self.is_headless {
                    w.is_minimized
                } else {
                    shell_win32::is_window_minimized(w.hwnd)
                };
                out.push(DockWindowInfo {
                    hwnd: w.hwnd,
                    is_minimized: live_min,
                    is_hidden: is_hwnd_app_hidden(w.hwnd),
                    last_active_seq: tracker.active_seq_for(w.hwnd),
                    last_minimized_seq: tracker.minimized_seq_for(w.hwnd),
                });
            }
            for raw in shell_win32::hidden_app_hwnds(&app.app_id) {
                if seen.insert(raw) {
                    out.push(DockWindowInfo {
                        hwnd: raw,
                        is_minimized: false,
                        is_hidden: true,
                        last_active_seq: tracker.active_seq_for(raw),
                        last_minimized_seq: tracker.minimized_seq_for(raw),
                    });
                }
            }
            out
        };

        let windows = build_infos(entry);
        let (fg_owned_by_entry, fg_owned_by_other, entry_was_active, remembered_dock_fg) =
            if let Some(snap) = press_snapshot {
                let fg_hwnd = snap.fg_hwnd;
                let owned_by_entry = snap.fg_app_id.as_deref() == Some(entry.app_id.as_str())
                    || (fg_hwnd != 0
                        && (entry.hwnds.contains(&fg_hwnd)
                            || entry.windows.iter().any(|w| w.hwnd == fg_hwnd)));
                let owned_by_other = snap
                    .fg_app_id
                    .as_deref()
                    .is_some_and(|id| id != entry.app_id)
                    || (fg_hwnd != 0
                        && !owned_by_entry
                        && entries.iter().any(|e| {
                            e.app_id != entry.app_id
                                && (e.hwnds.contains(&fg_hwnd)
                                    || e.windows.iter().any(|w| w.hwnd == fg_hwnd))
                        }));
                let was_active = snap.active_app_ids.contains(&entry.app_id);
                let remembered = snap.remembered_dock_fg.as_deref() == Some(entry.app_id.as_str());
                (owned_by_entry, owned_by_other, was_active, remembered)
            } else {
                let fg_hwnd = get_foreground_info().hwnd;
                let owned_by_entry = fg_hwnd != 0
                    && (entry.hwnds.contains(&fg_hwnd)
                        || entry.windows.iter().any(|w| w.hwnd == fg_hwnd));
                let owned_by_other = fg_hwnd != 0
                    && !owned_by_entry
                    && entries.iter().any(|e| {
                        e.app_id != entry.app_id
                            && (e.hwnds.contains(&fg_hwnd)
                                || e.windows.iter().any(|w| w.hwnd == fg_hwnd))
                    });
                let remembered = self
                    .last_dock_activated_app
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_deref()
                    .is_some_and(|id| id == entry.app_id);
                (owned_by_entry, owned_by_other, entry.is_active, remembered)
            };
        let is_foreground_app =
            fg_owned_by_entry || (!fg_owned_by_other && (entry_was_active || remembered_dock_fg));

        let prev_app_id = tracker
            .prev_fg_app_id
            .as_ref()
            .filter(|id| id.as_str() != entry.app_id)
            .cloned();
        let previous_app_windows = prev_app_id
            .as_deref()
            .and_then(|pid| entries.iter().find(|e| e.app_id == pid))
            .map(build_infos)
            .unwrap_or_default();

        let other_apps_windows = entries
            .iter()
            .filter(|e| e.app_id != entry.app_id && e.is_running)
            .map(|e| OtherAppWindows {
                app_id: e.app_id.clone(),
                windows: build_infos(e),
            })
            .filter(|o| !o.windows.is_empty())
            .collect();

        Some((
            slot_idx,
            DockClickInput {
                app_id: entry.app_id.clone(),
                exe_path: entry.exe_path.clone(),
                launch_path: entry.launch_path.clone(),
                is_running: entry.is_running,
                is_foreground_app,
                windows,
                previous_app_windows,
                other_apps_windows,
                modifiers,
                launch_anim_enabled: !self.effective_reduce_motion(),
            },
        ))
    }

    /// Records or clears the most recently Dock-activated app so rapid toggle clicks collapse
    /// reliably even before `WindowTracker`'s next asynchronous foreground scan.
    pub fn set_last_dock_activated_app(&self, app_id: Option<&str>) {
        let mut guard = self
            .last_dock_activated_app
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = app_id.map(str::to_owned);
    }

    /// Clears `is_active` on `app_id` immediately in `dock_entries` when minimized via Dock click.
    pub fn mark_dock_app_inactive(&self, app_id: &str) {
        let mut entries = self
            .dock_entries
            .write()
            .unwrap_or_else(|e| e.into_inner());
        for entry in entries.iter_mut() {
            if entry.app_id == app_id {
                entry.is_active = false;
            }
        }
    }

    /// Resolves a Dock-window-local DIP coordinate to the clicked/hovered Dock app or Recycle Bin,
    /// using the live synced non-leaving slot snapshot from `DockState` (when available) or
    /// auto-shrunk [`DockScaleMetrics`] fallback so leaving tombstones and auto-shrink never shift
    /// target indices.
    pub fn hit_test_dock_slot_dip(&self, client_x_dip: f32, client_y_dip: f32) -> Option<DockSlotHit> {
        let live_snap = self
            .dock_live_hit
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(snap) = live_snap {
            let rest = snap.resting_pill;
            let (anim_min_x, anim_max_x) = self.dock_anim_x_span_dip(rest);
            let eff = snap.effective_icon_dip.max(1.0);
            let headroom = (eff * 0.6).max(DOCK_FISHEYE_HEADROOM_DIP * (eff / 44.0));
            if client_y_dip < (rest.y - headroom).max(0.0) || client_y_dip > rest.y + rest.height {
                return None;
            }
            let min_x = rest.x.min(anim_min_x) - 16.0;
            let max_x = (rest.x + rest.width).max(anim_max_x) + 16.0;
            if client_x_dip < min_x || client_x_dip > max_x {
                return None;
            }
            let max_dist = eff * 0.75;
            enum BestCandidate {
                App(usize, f32, String),
                Downloads(f32),
                Trash(f32),
            }
            let mut best: Option<(BestCandidate, f32)> = None;
            for (visual_idx, cx, app_id) in snap.live_apps {
                let d = (cx - client_x_dip).abs();
                if d <= max_dist && best.as_ref().is_none_or(|(_, bd)| d < *bd) {
                    best = Some((BestCandidate::App(visual_idx, cx, app_id), d));
                }
            }
            if let Some((_, dl_cx)) = snap.downloads_stack {
                let dl_d = (dl_cx - client_x_dip).abs();
                if dl_d <= max_dist && best.as_ref().is_none_or(|(_, bd)| dl_d < *bd) {
                    best = Some((BestCandidate::Downloads(dl_cx), dl_d));
                }
            }
            let trash_d = (snap.recycle_bin.1 - client_x_dip).abs();
            if trash_d <= max_dist && best.as_ref().is_none_or(|(_, bd)| trash_d < *bd) {
                best = Some((BestCandidate::Trash(snap.recycle_bin.1), trash_d));
            }
            return match best {
                Some((BestCandidate::App(visual_idx, anchor_x_dip, app_id), _)) => {
                    let entry = self.find_dock_entry_by_app_id(&app_id)?;
                    Some(DockSlotHit::App {
                        index: visual_idx,
                        entry,
                        anchor_x_dip,
                    })
                }
                Some((BestCandidate::Downloads(anchor_x_dip), _)) => {
                    Some(DockSlotHit::DownloadsStack { anchor_x_dip })
                }
                Some((BestCandidate::Trash(anchor_x_dip), _)) => {
                    Some(DockSlotHit::RecycleBin { anchor_x_dip })
                }
                None => None,
            };
        }

        let layout = self.current_dock_layout();
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let app_count = entries.len();
        let cfg = self.current_dock_layout_config(&entries);
        let metrics = dock_scale_metrics_for_layout(app_count, &cfg, layout.monitor_width_dip());
        let rest = compute_dock_pill_bounds_for_layout_with_metrics(
            layout.dock_size_dip.0,
            layout.dock_size_dip.1,
            app_count,
            &cfg,
            &metrics,
        );
        let eff = metrics.effective_icon_dip;
        let headroom = (eff * 0.6).max(DOCK_FISHEYE_HEADROOM_DIP * (eff / 44.0));
        if client_y_dip < (rest.y - headroom).max(0.0) || client_y_dip > rest.y + rest.height {
            return None;
        }
        if client_x_dip < rest.x - 16.0 || client_x_dip > rest.x + rest.width + 16.0 {
            return None;
        }
        let local_x = client_x_dip - rest.x;
        let total = cfg.total_slots(app_count);
        let mut best_idx = 0usize;
        let mut best_dist = f32::MAX;
        for i in 0..total {
            let cx = metrics.slot_center_x_for_layout(i, app_count, cfg.pinned_count);
            let d = (cx - local_x).abs();
            if d < best_dist {
                best_dist = d;
                best_idx = i;
            }
        }
        if best_dist > eff * 0.75 {
            return None;
        }
        let anchor_x_dip =
            rest.x + metrics.slot_center_x_for_layout(best_idx, app_count, cfg.pinned_count);
        if best_idx < app_count {
            Some(DockSlotHit::App {
                index: best_idx,
                entry: entries[best_idx].clone(),
                anchor_x_dip,
            })
        } else if cfg.trailing_utility_count == 2 && best_idx == app_count {
            Some(DockSlotHit::DownloadsStack { anchor_x_dip })
        } else {
            Some(DockSlotHit::RecycleBin { anchor_x_dip })
        }
    }

}

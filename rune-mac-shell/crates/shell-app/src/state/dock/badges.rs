//! Dock unread badge annotations and wallpaper-adaptive running dot contrast.

use std::sync::atomic::Ordering;

use shell_ui::next_dark_running_dots_for_luma;
use shell_win32::{
    ActionCenterToast, DockAppEntry, compute_bgra_mean_luma, compute_unread_badge_count,
    current_windows_filetime, query_action_center_toasts,
};

use crate::state::runtime::ShellRuntime;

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

impl ShellRuntime {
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
}

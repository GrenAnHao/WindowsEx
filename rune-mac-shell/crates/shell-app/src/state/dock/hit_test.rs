//! Dock slot hit-testing, live hit snapshot mirroring, animated X span, and click-through state.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::RwLock;

use shell_ui::{DockBoundsDip, DockState, compute_dock_pill_bounds_for_layout_with_metrics};
use shell_win32::{
    DOCK_FISHEYE_HEADROOM_DIP, DockAppEntry, ScreenRectPx, canonical_app_family_stem,
    normalize_path_key, query_hwnd_exe_path_cached,
};

use crate::layout::dock_scale_metrics_for_layout;
use crate::state::runtime::ShellRuntime;

/// Global lock-free mirror of whether a Dock-anchored popover (context menu, Window Fan,
/// Downloads Stack) is currently open so `shell_dock_poll` immediately clamps upward Dock hit
/// headroom without taking any runtime lock.
pub(in crate::state) static DOCK_POPOVER_OPEN_GLOBAL: AtomicBool = AtomicBool::new(false);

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
pub(in crate::state) struct DockLiveHitSnapshot {
    resting_pill: DockBoundsDip,
    effective_icon_dip: f32,
    /// `(visual_slot_index, center_x_dip_in_window, app_id)` for live non-leaving app slots.
    live_apps: Vec<(usize, f32, String)>,
    /// Optional Downloads Stack `(visual_slot_index, center_x_dip_in_window)` when enabled.
    downloads_stack: Option<(usize, f32)>,
    /// `(visual_slot_index, center_x_dip_in_window)` for the trailing Recycle Bin slot.
    recycle_bin: (usize, f32),
}

pub(super) fn write_dock_live_hit_snapshot(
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

pub(crate) fn resolve_dock_slot_index_for_target(
    entries: &[DockAppEntry],
    app_id: Option<&str>,
    hwnd_fallback: isize,
    hwnd_exe_path: Option<&Path>,
) -> usize {
    if entries.is_empty() {
        return 0;
    }
    if let Some(idx) = entries.iter().position(|e| {
        let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
        let hwnd_match = hwnd_fallback != 0
            && (e.hwnds.contains(&hwnd_fallback)
                || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
        id_match || hwnd_match
    }) {
        return idx;
    }
    if let Some(exe_path) = hwnd_exe_path {
        let target_norm = normalize_path_key(exe_path);
        if !target_norm.is_empty()
            && let Some(idx) = entries.iter().position(|e| {
                e.exe_path
                    .as_deref()
                    .is_some_and(|p| normalize_path_key(p) == target_norm)
                    || e.launch_path
                        .as_deref()
                        .is_some_and(|p| normalize_path_key(p) == target_norm)
            })
        {
            return idx;
        }
        let target_family = canonical_app_family_stem(Some(exe_path), None, None, None);
        if let Some(ref family) = target_family
            && let Some(idx) = entries.iter().position(|e| {
                let entry_family = canonical_app_family_stem(
                    e.exe_path.as_deref().or(e.launch_path.as_deref()),
                    Some(e.app_id.as_str()),
                    None,
                    None,
                );
                entry_family.as_deref() == Some(family.as_str())
            })
        {
            return idx;
        }
    }
    entries.len() / 2
}

impl ShellRuntime {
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
        let direct_match = entries.iter().any(|e| {
            let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
            let hwnd_match = hwnd_fallback != 0
                && (e.hwnds.contains(&hwnd_fallback)
                    || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
            id_match || hwnd_match
        });
        let hwnd_exe = if !direct_match && hwnd_fallback != 0 {
            query_hwnd_exe_path_cached(hwnd_fallback)
        } else {
            None
        };
        let slot_idx = resolve_dock_slot_index_for_target(
            &entries,
            app_id,
            hwnd_fallback,
            hwnd_exe.as_deref(),
        );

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
        let win_x = f64::from(self.dock_surface.dock_window_pos_x_px.load(Ordering::Acquire));
        let win_y = f64::from(self.dock_surface.dock_window_pos_y_px.load(Ordering::Acquire));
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

    /// Lock-free Dock compositor position & animated horizontal span updates for the autohide poller.
    #[inline]
    pub fn publish_dock_window_pos(&self, pos_px: (i32, i32)) {
        self.dock_surface
            .dock_window_pos_x_px
            .store(pos_px.0, Ordering::Relaxed);
        self.dock_surface
            .dock_window_pos_y_px
            .store(pos_px.1, Ordering::Relaxed);
    }

    #[inline]
    pub fn dock_window_pos_px(&self) -> (i32, i32) {
        (
            self.dock_surface.dock_window_pos_x_px.load(Ordering::Relaxed),
            self.dock_surface.dock_window_pos_y_px.load(Ordering::Relaxed),
        )
    }

    #[inline]
    pub fn publish_dock_anim_x_span(&self, min_x: f32, max_x: f32) {
        self.dock_surface
            .dock_anim_x_min_bits
            .store(min_x.to_bits(), Ordering::Relaxed);
        self.dock_surface
            .dock_anim_x_max_bits
            .store(max_x.to_bits(), Ordering::Relaxed);
        self.dock_surface
            .dock_anim_valid
            .store(true, Ordering::Release);
    }

    #[inline]
    pub fn dock_anim_x_span_dip(&self, fallback: DockBoundsDip) -> (f32, f32) {
        if !self.dock_surface.dock_anim_valid.load(Ordering::Acquire) {
            return (fallback.x, fallback.x + fallback.width);
        }
        let min_x = f32::from_bits(
            self.dock_surface
                .dock_anim_x_min_bits
                .load(Ordering::Relaxed),
        );
        let max_x = f32::from_bits(
            self.dock_surface
                .dock_anim_x_max_bits
                .load(Ordering::Relaxed),
        );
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
        self.dock_surface
            .dock_click_through_applied
            .swap(desired_click_through, Ordering::AcqRel)
            != desired_click_through
    }

    /// Mirrors live (non-leaving) slot anchors and resting pill height from `DockState` so
    /// synchronous hit-testing (COM `IDropTarget::DragOver` / `Drop`) stays immune to `leaving`
    /// tombstones and auto-shrink geometry.
    pub fn sync_dock_live_hit_snapshot(&self, state: &DockState) {
        write_dock_live_hit_snapshot(&self.dock_live_hit, &self.dock_pill_height_dip_bits, state);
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

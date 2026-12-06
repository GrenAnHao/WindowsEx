// Spotlight monitor resolution, DIP/pixel placement calculation, and card height formula.

use std::ffi::c_void;
use std::mem::size_of;

use shell_compositor::{POPOVER_EDGE_MARGIN_DIP, RectPx};
use shell_ui::{
    SPOTLIGHT_CALC_ROW_HEIGHT_DIP, SPOTLIGHT_LIST_PADDING_DIP, SPOTLIGHT_MAX_VISIBLE_RESULTS,
    SPOTLIGHT_RESULT_ROW_HEIGHT_DIP, SPOTLIGHT_RESULTS_ROW_GAP_DIP,
    SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_TOP_RATIO, SPOTLIGHT_WIDTH_DIP,
};
use shell_win32::{DisplayDescriptor, MonitorMetrics, MonitorTopology, get_cursor_pos_px};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::layout::ShellWindowLayout;
use crate::state::ShellRuntime;
const MONITORINFOF_PRIMARY_FLAG: u32 = 1;

/// Pure state-machine decision when Spotlight is triggered on `target_hmonitor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotlightTriggerAction {
    /// Spotlight is currently closed: open centered on `hmonitor`.
    OpenOn(isize),
    /// Spotlight is already open on a DIFFERENT monitor: do NOT close it 鈥?seamlessly relocate,
    /// rescale for the target monitor's effective DPI, and re-focus its search input on `hmonitor`.
    RelocateTo(isize),
    /// Spotlight is already open on the SAME monitor: toggle it closed.
    Close,
}

/// Pure transition deciding whether triggering Spotlight on `target_hmonitor` should open,
/// cross-monitor relocate, or close Spotlight.
#[inline]
pub const fn decide_spotlight_trigger_action(
    is_open: bool,
    active_monitor: Option<isize>,
    target_hmonitor: isize,
) -> SpotlightTriggerAction {
    if !is_open {
        return SpotlightTriggerAction::OpenOn(target_hmonitor);
    }
    match active_monitor {
        Some(active) if active == target_hmonitor => SpotlightTriggerAction::Close,
        Some(_) => SpotlightTriggerAction::RelocateTo(target_hmonitor),
        None if target_hmonitor != 0 => SpotlightTriggerAction::RelocateTo(target_hmonitor),
        None => SpotlightTriggerAction::Close,
    }
}

/// Complete physical & logical geometry computed for presenting Spotlight on a target display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpotlightPlacementPx {
    pub monitor_hmonitor: isize,
    pub dpi: u32,
    pub dpi_scale: f32,
    pub shadow_margin_dip: f32,
    pub shadow_margin_px: i32,
    /// Inner Spotlight card rectangle in virtual-desktop physical screen pixels.
    pub card_rect_px: RectPx,
    /// Outer Spotlight HWND rectangle (including transparent shadow margin) in virtual-desktop
    /// physical screen pixels, safely clamped within `target_monitor.rc_monitor`.
    pub outer_rect_px: RectPx,
    /// Interactive card rectangle strictly in local client physical pixels
    /// `(shadow_margin_px, shadow_margin_px, shadow_margin_px + card_w, shadow_margin_px + card_h)`.
    pub inner_card_client_rect_px: RectPx,
    /// Logical DIP offset of the inner card inside the outer HWND.
    pub card_offset_dip: (f32, f32),
    /// Logical DIP size of the outer HWND.
    pub outer_size_dip: (f32, f32),
    /// Logical DIP size of the inner Spotlight card.
    pub card_size_dip: (f32, f32),
}

#[inline]
pub(super) fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.max(0.5)
    } else {
        1.0
    }
}

/// Pure offline target-monitor resolver for Spotlight triggers.
///
/// Priority order:
/// 1. `explicit_monitor`: non-zero `Some(hmon)` present in `topology` always takes precedence
///    (Path A: clicking the Search icon / Workspace entry on a specific display's `MenuBar`).
/// 2. `cursor_pos`: `Some((x, y))` resolves the monitor containing `(x, y)` (supporting negative
///    left-secondary coordinates and positive-Y bottom-secondary coordinates), or the nearest
///    monitor when `(x, y)` falls outside all rects (`MONITOR_DEFAULTTONEAREST` semantics).
/// 3. Primary display fallback (`topology.primary()`).
#[allow(dead_code)]
pub fn resolve_spotlight_target_monitor(
    explicit_monitor: Option<isize>,
    cursor_pos: Option<(i32, i32)>,
    topology: &MonitorTopology,
) -> Option<DisplayDescriptor> {
    resolve_spotlight_target_monitor_with_fallback(explicit_monitor, cursor_pos, None, topology)
}

/// Extended pure offline target-monitor resolver including the foreground-window monitor fallback
/// used strictly when `explicit_monitor` is absent AND `GetCursorPos` is unavailable.
///
/// Priority order: `explicit_monitor` -> `cursor_pos` -> `foreground_monitor` -> `topology.primary()`.
pub fn resolve_spotlight_target_monitor_with_fallback(
    explicit_monitor: Option<isize>,
    cursor_pos: Option<(i32, i32)>,
    foreground_monitor: Option<isize>,
    topology: &MonitorTopology,
) -> Option<DisplayDescriptor> {
    if let Some(hmon) = explicit_monitor.filter(|&h| h != 0)
        && let Some(&desc) = topology.find_by_hmonitor(hmon)
    {
        return Some(desc);
    }

    if let Some((cx, cy)) = cursor_pos {
        if let Some(&desc) = topology.monitor_at_point(cx, cy) {
            return Some(desc);
        }
        if let Some(nearest) = nearest_monitor_to_point(cx, cy, topology) {
            return Some(nearest);
        }
    }

    if let Some(fg_hmon) = foreground_monitor.filter(|&h| h != 0)
        && let Some(&desc) = topology.find_by_hmonitor(fg_hmon)
    {
        return Some(desc);
    }

    topology.primary().copied()
}

fn nearest_monitor_to_point(x: i32, y: i32, topology: &MonitorTopology) -> Option<DisplayDescriptor> {
    let x64 = i64::from(x);
    let y64 = i64::from(y);
    topology
        .monitors()
        .iter()
        .copied()
        .min_by_key(|desc| {
            let (left, top, right, bottom) = desc.metrics.monitor_rect_px();
            let l64 = i64::from(left);
            let t64 = i64::from(top);
            let r64 = i64::from(right.saturating_sub(1).max(left));
            let b64 = i64::from(bottom.saturating_sub(1).max(top));
            let dx = if x64 < l64 {
                l64 - x64
            } else if x64 > r64 {
                x64 - r64
            } else {
                0
            };
            let dy = if y64 < t64 {
                t64 - y64
            } else if y64 > b64 {
                y64 - b64
            } else {
                0
            };
            let dist_sq = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
            (dist_sq, !desc.is_primary, desc.hmonitor)
        })
}

/// Computes exact signed physical-pixel Spotlight placement on `monitor` at `monitor.metrics.scale`:
/// - Horizontally centered on `rc_monitor`: `x = rc_monitor.left + (rc_monitor.width() - win_w) / 2`
/// - Vertically anchored at the 20% golden visual line minus top shadow margin:
///   `y = rc_monitor.top + (rc_monitor.height() as f32 * 0.20).round() as i32 - shadow_top_px`
/// - Clamped safely within `rc_monitor` (guaranteeing `min <= max` before `.clamp`) with pure
///   signed `i32` / `f32` arithmetic supporting negative `left` and mixed DPI.
/// - Produces strictly local `(0, 0)`-based `inner_card_client_rect_px` with zero screen offset.
pub fn compute_spotlight_placement_for_monitor(
    card_size_dip: (f32, f32),
    shadow_margin_dip: f32,
    monitor: DisplayDescriptor,
) -> SpotlightPlacementPx {
    let dpi_scale = sanitize_scale(monitor.metrics.scale);
    let dpi = if monitor.metrics.dpi > 0 {
        monitor.metrics.dpi
    } else {
        (dpi_scale * 96.0).round().clamp(48.0, 960.0) as u32
    };
    let (mon_left, mon_top, mon_right, mon_bottom) = monitor.metrics.monitor_rect_px();
    let mon_w = mon_right.saturating_sub(mon_left).max(1);
    let mon_h = mon_bottom.saturating_sub(mon_top).max(1);

    let card_w_dip = if card_size_dip.0.is_finite() {
        card_size_dip.0.max(1.0)
    } else {
        SPOTLIGHT_WIDTH_DIP
    };
    let card_h_dip = if card_size_dip.1.is_finite() {
        card_size_dip.1.max(1.0)
    } else {
        SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0
    };
    let clean_shadow_dip = if shadow_margin_dip.is_finite() {
        shadow_margin_dip.max(0.0)
    } else {
        0.0
    };

    let card_w_px = (card_w_dip * dpi_scale).round().max(1.0) as i32;
    let card_h_px = (card_h_dip * dpi_scale).round().max(1.0) as i32;
    let shadow_margin_px = (clean_shadow_dip * dpi_scale).ceil() as i32;
    let win_w = card_w_px.saturating_add(shadow_margin_px.saturating_mul(2));
    let win_h = card_h_px.saturating_add(shadow_margin_px.saturating_mul(2));

    let edge_pad_px = if shadow_margin_px > 0 {
        0
    } else {
        (POPOVER_EDGE_MARGIN_DIP * dpi_scale).round().max(0.0) as i32
    };

    let raw_x = mon_left.saturating_add((mon_w - win_w) / 2);
    let min_x = mon_left.saturating_add(edge_pad_px);
    let max_x = mon_right
        .saturating_sub(edge_pad_px)
        .saturating_sub(win_w)
        .max(min_x);
    let outer_x = raw_x.clamp(min_x, max_x);

    let golden_top_offset_px = ((mon_h as f32) * SPOTLIGHT_TOP_RATIO).round() as i32;
    let raw_y = mon_top
        .saturating_add(golden_top_offset_px)
        .saturating_sub(shadow_margin_px);
    let min_y = mon_top.saturating_add(edge_pad_px);
    let max_y = mon_bottom
        .saturating_sub(edge_pad_px)
        .saturating_sub(win_h)
        .max(min_y);
    let outer_y = raw_y.clamp(min_y, max_y);

    let outer_rect_px = RectPx::new(
        outer_x,
        outer_y,
        outer_x.saturating_add(win_w),
        outer_y.saturating_add(win_h),
    );
    let card_left = outer_x.saturating_add(shadow_margin_px);
    let card_top = outer_y.saturating_add(shadow_margin_px);
    let card_rect_px = RectPx::new(
        card_left,
        card_top,
        card_left.saturating_add(card_w_px),
        card_top.saturating_add(card_h_px),
    );
    let inner_card_client_rect_px = RectPx::new(
        shadow_margin_px,
        shadow_margin_px,
        shadow_margin_px.saturating_add(card_w_px),
        shadow_margin_px.saturating_add(card_h_px),
    );
    let card_offset_dip = (
        shadow_margin_px as f32 / dpi_scale,
        shadow_margin_px as f32 / dpi_scale,
    );
    let outer_size_dip = (win_w as f32 / dpi_scale, win_h as f32 / dpi_scale);

    SpotlightPlacementPx {
        monitor_hmonitor: monitor.hmonitor,
        dpi,
        dpi_scale,
        shadow_margin_dip: clean_shadow_dip,
        shadow_margin_px,
        card_rect_px,
        outer_rect_px,
        inner_card_client_rect_px,
        card_offset_dip,
        outer_size_dip,
        card_size_dip: (card_w_dip, card_h_dip),
    }
}

pub(super) fn display_descriptor_from_layout(
    layout: ShellWindowLayout,
    primary_hmonitor: isize,
) -> DisplayDescriptor {
    let left = layout.monitor_origin.0;
    let top = layout.monitor_origin.1;
    let w = (layout.monitor_size_px.0.min(i32::MAX as u32) as i32).max(1);
    let h = (layout.monitor_size_px.1.min(i32::MAX as u32) as i32).max(1);
    let dpi = (layout.scale * 96.0).round().clamp(48.0, 960.0) as u32;
    DisplayDescriptor {
        hmonitor: primary_hmonitor,
        metrics: MonitorMetrics::from_raw(left, top, left.saturating_add(w), top.saturating_add(h), dpi),
        is_primary: true,
    }
}

pub(super) fn query_display_descriptor_for_hmonitor(hmon: isize) -> Option<DisplayDescriptor> {
    if hmon == 0 {
        return None;
    }
    let handle = HMONITOR(hmon as *mut c_void);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `cbSize` is initialized and `GetMonitorInfoW` validates `handle`.
    if !unsafe { GetMonitorInfoW(handle, &mut info).as_bool() } {
        return None;
    }
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: `handle` passed `GetMonitorInfoW` above.
    let dpi = if unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
        .is_ok()
        && dpi_x > 0
    {
        dpi_x
    } else {
        96
    };
    let is_primary = (info.dwFlags & MONITORINFOF_PRIMARY_FLAG) != 0;
    let mut desc = DisplayDescriptor::from_raw(
        hmon,
        info.rcMonitor.left,
        info.rcMonitor.top,
        info.rcMonitor.right,
        info.rcMonitor.bottom,
        dpi,
        is_primary,
    );
    desc.metrics = desc.metrics.with_work_rect(
        info.rcWork.left,
        info.rcWork.top,
        info.rcWork.right,
        info.rcWork.bottom,
    );
    Some(desc)
}

fn query_live_hmonitor_from_point(cx: i32, cy: i32) -> Option<isize> {
    // SAFETY: `MonitorFromPoint` is a pure read-only Win32 monitor hit query.
    let hmon = unsafe { MonitorFromPoint(POINT { x: cx, y: cy }, MONITOR_DEFAULTTONEAREST) };
    (!hmon.is_invalid())
        .then_some(hmon.0 as isize)
        .filter(|&h| h != 0)
}

fn query_live_foreground_hmonitor() -> Option<isize> {
    // SAFETY: `GetForegroundWindow` and `MonitorFromWindow` are safe read-only queries.
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return None;
    }
    let hmon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    (!hmon.is_invalid())
        .then_some(hmon.0 as isize)
        .filter(|&h| h != 0)
}

pub(super) fn resolve_runtime_target_monitor(
    explicit_monitor: Option<isize>,
    runtime: &ShellRuntime,
) -> DisplayDescriptor {
    let cached_topo = runtime.current_monitor_topology();
    if runtime.is_headless {
        return resolve_spotlight_target_monitor_with_fallback(
            explicit_monitor,
            None,
            None,
            &cached_topo,
        )
        .unwrap_or_else(|| {
            display_descriptor_from_layout(runtime.current_layout(), runtime.primary_monitor_id())
        });
    }

    let live_topo = MonitorTopology::enumerate_live();
    let topo = if live_topo.is_empty() {
        cached_topo.clone()
    } else {
        live_topo
    };

    // Path A: explicit MenuBar HMONITOR always takes priority.
    if let Some(hmon) = explicit_monitor.filter(|&h| h != 0) {
        if let Some(&desc) = topo.find_by_hmonitor(hmon) {
            return desc;
        }
        if let Some(&desc) = cached_topo.find_by_hmonitor(hmon) {
            return desc;
        }
        if let Some(desc) = query_display_descriptor_for_hmonitor(hmon) {
            return desc;
        }
    }

    // Path B: live cursor monitor (`MonitorFromPoint(GetCursorPos(), MONITOR_DEFAULTTONEAREST)`).
    // Only when `GetCursorPos` fails do we fall back to `MonitorFromWindow(GetForegroundWindow())`.
    if let Some((cx, cy)) = get_cursor_pos_px() {
        if let Some(cursor_hmon) = query_live_hmonitor_from_point(cx, cy) {
            if let Some(&desc) = topo.find_by_hmonitor(cursor_hmon) {
                return desc;
            }
            if let Some(desc) = query_display_descriptor_for_hmonitor(cursor_hmon) {
                return desc;
            }
        }
        if let Some(desc) = resolve_spotlight_target_monitor(None, Some((cx, cy)), &topo) {
            return desc;
        }
    } else if let Some(fg_hmon) = query_live_foreground_hmonitor() {
        if let Some(&desc) = topo.find_by_hmonitor(fg_hmon) {
            return desc;
        }
        if let Some(desc) = query_display_descriptor_for_hmonitor(fg_hmon) {
            return desc;
        }
    }

    topo.primary()
        .copied()
        .or_else(|| cached_topo.primary().copied())
        .unwrap_or_else(|| {
            display_descriptor_from_layout(runtime.current_layout(), runtime.primary_monitor_id())
        })
}

/// Computes the exact Spotlight card height in DIPs matching `shell_ui::compute_spotlight_height_dip`.
pub fn exact_spotlight_height_dip(has_calc: bool, result_count: usize) -> f32 {
    let mut height = SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0;
    if has_calc {
        height += 1.0 + SPOTLIGHT_CALC_ROW_HEIGHT_DIP;
    }
    let visible = result_count.min(SPOTLIGHT_MAX_VISIBLE_RESULTS);
    if visible > 0 {
        height += 1.0
            + SPOTLIGHT_LIST_PADDING_DIP * 2.0
            + visible as f32 * SPOTLIGHT_RESULT_ROW_HEIGHT_DIP
            + (visible.saturating_sub(1)) as f32 * SPOTLIGHT_RESULTS_ROW_GAP_DIP;
    }
    height
}

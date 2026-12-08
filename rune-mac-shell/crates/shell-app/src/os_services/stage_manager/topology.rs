//! Multi-monitor seam graph resolution, auto Left/Right sidebar mirroring, `185 DIP` occlusion
//! detection, and RDP / ToDesk remote-control detection + edge guide pill geometry.

use std::mem::size_of;

use shell_ui::{Rect2D, STAGE_SIDEBAR_OCCLUSION_BAND_DIP, SidebarEdge};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
use windows::core::BOOL;
use shell_win32::OwnedHandle;

use super::bus::{SeamBarrierZone, rect_phys_to_dip};

const SEAM_ADJACENCY_TOLERANCE_PX: i32 = 8;
const SEAM_MIN_VERTICAL_OVERLAP_RATIO: f32 = 0.15;
const SEAM_CORNER_TRIM_PX: i32 = 8;

/// Raw monitor geometry entry used both in live enumeration and pure multi-monitor unit tests.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorGeoInput {
    pub device: String,
    pub monitor_rect_phys: (i32, i32, i32, i32),
    pub work_rect_phys: (i32, i32, i32, i32),
    pub dpi: u32,
    pub scale: f32,
}

/// Solved Stage Manager configuration & seam barrier for one monitor.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorStageTopology {
    pub device: String,
    pub edge: SidebarEdge,
    pub is_seam_edge: bool,
    pub barrier: Option<SeamBarrierZone>,
    pub monitor_rect_phys: (i32, i32, i32, i32),
    pub work_rect_phys: (i32, i32, i32, i32),
    pub monitor_rect_dip: Rect2D,
    pub work_rect_dip: Rect2D,
    pub scale: f32,
}

/// Resolves auto-mirrored Left/Right sidebar docking and seam speed-bump barrier zones across all
/// displays (`8 px` seam tolerance, `>= 15%` vertical overlap ratio, `[work.top+8, work.bottom-8]`).
pub fn build_multi_monitor_topology(
    monitors: &[MonitorGeoInput],
    force_left_all: bool,
) -> Vec<MonitorStageTopology> {
    monitors
        .iter()
        .enumerate()
        .map(|(idx, mon)| {
            let (ml, mt, mr, mb) = mon.monitor_rect_phys;
            let (wl, wt, wr, wb) = mon.work_rect_phys;

            let left_seam = monitors.iter().enumerate().any(|(j, other)| {
                j != idx
                    && (ml - other.monitor_rect_phys.2).abs() <= SEAM_ADJACENCY_TOLERANCE_PX
                    && vertical_overlap_ratio(mt, mb, other.monitor_rect_phys.1, other.monitor_rect_phys.3)
                        >= SEAM_MIN_VERTICAL_OVERLAP_RATIO
            });
            let right_seam = monitors.iter().enumerate().any(|(j, other)| {
                j != idx
                    && (mr - other.monitor_rect_phys.0).abs() <= SEAM_ADJACENCY_TOLERANCE_PX
                    && vertical_overlap_ratio(mt, mb, other.monitor_rect_phys.1, other.monitor_rect_phys.3)
                        >= SEAM_MIN_VERTICAL_OVERLAP_RATIO
            });

            let edge = if !force_left_all && left_seam && !right_seam {
                SidebarEdge::Right
            } else {
                SidebarEdge::Left
            };
            let is_seam_edge = match edge {
                SidebarEdge::Left => left_seam,
                SidebarEdge::Right => right_seam,
            };

            let barrier = if is_seam_edge {
                let seam_x = match edge {
                    SidebarEdge::Left => ml,
                    SidebarEdge::Right => mr.saturating_sub(1),
                };
                let top_trim = wt.saturating_add(SEAM_CORNER_TRIM_PX);
                let bot_trim = wb.saturating_sub(SEAM_CORNER_TRIM_PX).max(top_trim + 1);
                Some(SeamBarrierZone {
                    mon_idx: idx,
                    edge,
                    seam_x_phys: seam_x,
                    seam_top_phys: top_trim,
                    seam_bottom_phys: bot_trim,
                    dpi_scale_milli: (mon.scale * 1000.0).round().max(1000.0) as u32,
                })
            } else {
                None
            };

            MonitorStageTopology {
                device: mon.device.clone(),
                edge,
                is_seam_edge,
                barrier,
                monitor_rect_phys: mon.monitor_rect_phys,
                work_rect_phys: mon.work_rect_phys,
                monitor_rect_dip: rect_phys_to_dip(ml, mt, mr, mb, mon.scale),
                work_rect_dip: rect_phys_to_dip(wl, wt, wr, wb, mon.scale),
                scale: mon.scale,
            }
        })
        .collect()
}

fn vertical_overlap_ratio(t1: i32, b1: i32, t2: i32, b2: i32) -> f32 {
    let h1 = (b1 - t1).max(1) as f32;
    let h2 = (b2 - t2).max(1) as f32;
    let overlap = (b1.min(b2) - t1.max(t2)).max(0) as f32;
    overlap / h1.min(h2)
}

/// Returns `true` when any visible active-stage window overlaps the `185.0 DIP` sidebar safety band.
pub fn is_sidebar_occluded(
    active_window_rects: &[Rect2D],
    work_rect_dip: Rect2D,
    edge: SidebarEdge,
) -> bool {
    let band = match edge {
        SidebarEdge::Left => Rect2D {
            left: work_rect_dip.left,
            top: work_rect_dip.top,
            right: (work_rect_dip.left + STAGE_SIDEBAR_OCCLUSION_BAND_DIP).min(work_rect_dip.right),
            bottom: work_rect_dip.bottom,
        },
        SidebarEdge::Right => Rect2D {
            left: (work_rect_dip.right - STAGE_SIDEBAR_OCCLUSION_BAND_DIP).max(work_rect_dip.left),
            top: work_rect_dip.top,
            right: work_rect_dip.right,
            bottom: work_rect_dip.bottom,
        },
    };
    active_window_rects.iter().any(|r| r.intersects(band))
}

/// Computes `(visual_pill_dip, hit_rect_dip)` (`4.5x84 DIP` visual / `14x160 DIP` hit) along
/// `edge` for remote desktop (`RDP` / `ToDesk` / `Sunlogin`) edge summon fallback.
pub fn compute_rdp_guide_pill_rects(
    work_rect_dip: Rect2D,
    edge: SidebarEdge,
) -> (Rect2D, Rect2D) {
    let cy = work_rect_dip.center_y();
    let vis_w = 4.5f32;
    let vis_h = 84.0f32;
    let hit_w = 14.0f32;
    let hit_h = 160.0f32;
    match edge {
        SidebarEdge::Left => (
            Rect2D::from_xywh(work_rect_dip.left + 2.0, cy - vis_h * 0.5, vis_w, vis_h),
            Rect2D::from_xywh(work_rect_dip.left, cy - hit_h * 0.5, hit_w, hit_h),
        ),
        SidebarEdge::Right => (
            Rect2D::from_xywh(work_rect_dip.right - vis_w - 2.0, cy - vis_h * 0.5, vis_w, vis_h),
            Rect2D::from_xywh(work_rect_dip.right - hit_w, cy - hit_h * 0.5, hit_w, hit_h),
        ),
    }
}

/// Detects active RDP session (`SM_REMOTESESSION`) or common remote-control helpers (`ToDesk`,
/// `Sunlogin`, `AnyDesk`, `Parsec`) so `T1` automatically disables relative pressure clamping and
/// shows the subtle in-screen edge guide pill.
pub fn detect_rdp_or_remote_session() -> bool {
    if unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0 {
        return true;
    }
    let Ok(snap_raw) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return false;
    };
    let Some(_snap) = OwnedHandle::from_raw(snap_raw) else {
        return false;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(_snap.0, &mut entry) }.is_err() {
        return false;
    }
    loop {
        let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
        if name.contains("todesk")
            || name.contains("sunlogin")
            || name.contains("anydesk")
            || name.contains("parsec")
        {
            return true;
        }
        if unsafe { Process32NextW(_snap.0, &mut entry) }.is_err() {
            break;
        }
    }
    false
}

/// Returns `true` when window is OS-minimized (`IsIconic`) or carries `-32000` sentinel coordinates.
#[inline]
pub fn is_minimized_or_sentinel_rect(is_iconic: bool, rect_px: (i32, i32, i32, i32)) -> bool {
    is_iconic
        || rect_px.0 <= -10_000
        || rect_px.1 <= -10_000
        || rect_px.2 <= rect_px.0
        || rect_px.3 <= rect_px.1
}

/// Resolves target monitor without migrating minimized/sentinel windows (`-32000, -32000`) to an
/// adjacent left monitor (`[-1920..0]`): preserves `existing_monitor` whenever `IsIconic` / sentinel,
/// and for first-time discovery evaluates the center of `normal_rect_px` (`rcNormalPosition`).
pub fn resolve_safe_monitor_for_window(
    monitors: &[MonitorGeoInput],
    existing_monitor: Option<&str>,
    is_iconic: bool,
    current_rect_px: (i32, i32, i32, i32),
    normal_rect_px: Option<(i32, i32, i32, i32)>,
) -> String {
    if is_minimized_or_sentinel_rect(is_iconic, current_rect_px)
        && let Some(existing) = existing_monitor
        && !existing.is_empty()
    {
        return existing.to_string();
    }
    let probe_rect = if !is_minimized_or_sentinel_rect(false, current_rect_px) && !is_iconic {
        current_rect_px
    } else if let Some(nr) = normal_rect_px
        && !is_minimized_or_sentinel_rect(false, nr)
    {
        nr
    } else if let Some(existing) = existing_monitor
        && !existing.is_empty()
    {
        return existing.to_string();
    } else {
        return monitors
            .first()
            .map(|m| m.device.clone())
            .unwrap_or_else(|| "\\\\.\\DISPLAY1".to_string());
    };
    let cx = (probe_rect.0 + probe_rect.2) / 2;
    let cy = (probe_rect.1 + probe_rect.3) / 2;
    if let Some(m) = monitors.iter().find(|m| {
        cx >= m.monitor_rect_phys.0
            && cx < m.monitor_rect_phys.2
            && cy >= m.monitor_rect_phys.1
            && cy < m.monitor_rect_phys.3
    }) {
        return m.device.clone();
    }
    monitors
        .iter()
        .min_by_key(|m| {
            let mx = ((m.monitor_rect_phys.0 + m.monitor_rect_phys.2) / 2) as i64;
            let my = ((m.monitor_rect_phys.1 + m.monitor_rect_phys.3) / 2) as i64;
            let dx = i64::from(cx) - mx;
            let dy = i64::from(cy) - my;
            dx * dx + dy * dy
        })
        .map(|m| m.device.clone())
        .unwrap_or_else(|| "\\\\.\\DISPLAY1".to_string())
}

/// Validates that `cur_rect_px` intersects `target_work_px` by at least `120 x 80 px`; if not
/// (off-screen or drifted onto a neighbor display), returns `Some(clamped_rect_px)` pulling back
/// to `saved_rect_px` (if valid on target work area) or centering cleanly inside `target_work_px`.
pub fn clamp_window_rect_to_monitor_work_area(
    cur_rect_px: (i32, i32, i32, i32),
    saved_rect_px: Option<(i32, i32, i32, i32)>,
    target_work_px: (i32, i32, i32, i32),
) -> Option<(i32, i32, i32, i32)> {
    let intersects_enough = |r: (i32, i32, i32, i32)| -> bool {
        if r.0 <= -10_000 || r.1 <= -10_000 || r.2 <= r.0 || r.3 <= r.1 {
            return false;
        }
        let iw = r.2.min(target_work_px.2) - r.0.max(target_work_px.0);
        let ih = r.3.min(target_work_px.3) - r.1.max(target_work_px.1);
        iw >= 120 && ih >= 80
    };
    if intersects_enough(cur_rect_px) {
        return None;
    }
    if let Some(saved) = saved_rect_px
        && intersects_enough(saved)
    {
        return Some(saved);
    }
    let work_w = (target_work_px.2 - target_work_px.0).max(320);
    let work_h = (target_work_px.3 - target_work_px.1).max(240);
    let cur_w = (cur_rect_px.2 - cur_rect_px.0).clamp(320, work_w);
    let cur_h = (cur_rect_px.3 - cur_rect_px.1).clamp(240, work_h);
    let left = target_work_px.0 + (work_w - cur_w) / 2;
    let top = target_work_px.1 + (work_h - cur_h) / 2;
    Some((left, top, left + cur_w, top + cur_h))
}

/// Enumerates live Win32 monitors with exact `MONITORINFOEXW::szDevice`, work area, and effective DPI.
pub(super) fn enumerate_monitor_geo_inputs() -> Vec<MonitorGeoInput> {
    let mut out: Vec<MonitorGeoInput> = Vec::new();
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<MonitorGeoInput>) };
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(hmon, (&mut mi as *mut MONITORINFOEXW).cast::<MONITORINFO>()) }
            .as_bool()
        {
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_err()
                || dpi_x == 0
            {
                dpi_x = 96;
            }
            let len = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
            let device = String::from_utf16_lossy(&mi.szDevice[..len]);
            let mr = mi.monitorInfo.rcMonitor;
            let wr = mi.monitorInfo.rcWork;
            list.push(MonitorGeoInput {
                device: if device.is_empty() {
                    format!("DISPLAY_{}", list.len() + 1)
                } else {
                    device
                },
                monitor_rect_phys: (mr.left, mr.top, mr.right, mr.bottom),
                work_rect_phys: (wr.left, wr.top, wr.right, wr.bottom),
                dpi: dpi_x,
                scale: (dpi_x as f32 / 96.0).max(1.0),
            });
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut out as *mut Vec<_> as isize));
    }
    out
}

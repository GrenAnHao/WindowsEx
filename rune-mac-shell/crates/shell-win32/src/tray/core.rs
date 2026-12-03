use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows::Win32::System::Threading::{GetCurrentProcessId, IsWow64Process, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE};
use windows::Win32::UI::Controls::{TBBUTTON, TBSTATE_HIDDEN, TB_AUTOSIZE, TB_BUTTONCOUNT, TB_COMMANDTOINDEX, TB_GETBUTTON, TB_GETITEMRECT, TB_GETSTATE, TB_SETSTATE};
use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, FindWindowW, GetParent, GetWindowThreadProcessId, HICON, IsWindow, PostMessageW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP};
use windows::core::{BOOL, PCWSTR, w};
use crate::Result;
use crate::explorer_guard::{find_explorer_primary_tray_hwnd, shell_owner_pid};
use crate::icons::{IconRgba, decode_hicon_3state, decode_hicon_with_fallback, extract_tray_stage_c_fallback_icon, icon_has_visible_alpha_above};
use crate::raii::{OwnedHandle, RemoteAllocGuard};

use super::click::make_dword;
use super::enumerate::{enumerate_notify_icon_settings, is_windows_show_all_tray_icons_enabled, read_hwnd_class, sanitize_tray_tooltip};
use super::popup_guard::{MK_LBUTTON_FLAG, MK_RBUTTON_FLAG};
use super::registry_sync::read_notify_icon_reg_metadata;
use super::state::make_tray_id;
use super::types::{BLANK_FRAME_HASH, ExplorerAllowlistedTrayGuid, MAX_TOOLBAR_BUTTONS, MergedToolbarTrayItem, NIS_HIDDEN_FLAG, NOTIFYICON_VERSION_3, NotifyIconRegRecord, RawToolbarTrayItem, TBSTATE_HIDDEN_FLAG, TRAY_BLINK_IDLE_CLEAR_MS, TRAY_BLINK_RECHECK_MS, TRAY_BLINK_WINDOW_MS, TRAY_CLASS_IDENTITY_PREFIX, TRAY_GHOST_HOLD_MS, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD, TrayButtonDiag, TrayButtonOutcome, TrayClickKind, TrayFilterReason, TrayIconEntry, TrayIdentityKind, TrayMergeReport, TrayRuntimeKey, TrayToolbarContainer, TrayToolbarContainerDiag, TrayToolbarScanDiag, classify_explorer_allowlisted_guid, default_is_promoted_for_source, find_matching_reg_record, is_class_identity, merge_toolbar_tray_items_with_report, normalized_guid_string};

/// Toolbar icon cache fingerprint `(hwnd, u_id, h_icon as usize, i_bitmap, dw_state, tb_state)`.
/// When unchanged across polls, GDI `GetIconInfo` / `DrawIconEx` is skipped completely.
pub type ToolbarIconFingerprint = (isize, u32, usize, i32, u32, u8);

/// 3-state real-time decode result of `TRAYDATA.hIcon` / `NOTIFYICONDATA.hIcon`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayIconFrame {
    /// `GetIconInfo` / dual-backdrop `DrawIconEx` succeeded AND at least one pixel has `alpha > 4`.
    Visible(IconRgba),
    /// `raw_hicon != 0` AND `GetIconInfo` + dual-backdrop `DrawIconEx` succeeded (`TRUE`),
    /// yet every decoded pixel is transparent (`alpha <= 4`) — e.g. WeChat / QQ / Feishu
    /// unread blink-off frame.
    ///
    /// STRICTLY FORBIDDEN to trigger Stage C fallback (`GCLP_HICONSM` / `SHGetFileInfoW(exe_path)`).
    IntentionalBlank,
    /// `raw_hicon == 0`, or `GetIconInfo` / `DrawIconEx` failed (`FALSE`).
    InvalidOrMissing,
}

/// Returns `true` iff `icon` contains at least one visible pixel with
/// `alpha > TRAY_ICON_VISIBLE_ALPHA_THRESHOLD` (`4`).
#[inline]
pub fn tray_icon_has_visible_pixels(icon: &IconRgba) -> bool {
    icon_has_visible_alpha_above(icon, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD)
}

/// Fast 64-bit FNV-1a pixel hash for a tray icon frame:
/// - Returns [`BLANK_FRAME_HASH`] (`0`) when `icon` is `None` or contains no pixel with `alpha > 4`.
/// - Returns a guaranteed non-zero 64-bit hash (`0` remapped to `1`) for any visible icon frame.
#[inline]
pub fn compute_tray_frame_hash(icon: Option<&IconRgba>) -> u64 {
    let Some(icon) = icon else {
        return BLANK_FRAME_HASH;
    };
    if !tray_icon_has_visible_pixels(icon) {
        return BLANK_FRAME_HASH;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in icon.width.to_le_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for b in icon.height.to_le_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &b in &icon.pixels {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if hash == BLANK_FRAME_HASH { 1 } else { hash }
}

/// Decodes a live Win32 `HICON` into a 3-state [`TrayIconFrame`] with immediate RAII GDI cleanup
/// and zero Stage C `.exe` fallback or AppsLauncher white squircle plates.
#[inline]
pub fn decode_tray_hicon_frame(hicon: HICON, target_px: u32) -> TrayIconFrame {
    decode_hicon_3state(hicon, target_px)
}

/// Returns the tiered MenuBar tray icon pixel size for the active DPI scale factor:
/// `32×32` for `100%–150%` DPI, `48×48` for `> 150%` (e.g. 200% 4K).
#[inline]
pub fn tray_icon_target_px_for_dpi(scale_factor: f32) -> u32 {
    if scale_factor > 1.5 { 48 } else { 32 }
}

pub(super) fn query_default_tray_icon_size_px() -> u32 {
    tray_icon_target_px_for_dpi(crate::dpi::query_primary_monitor_metrics().scale)
}

/// Bilinearly downscales a premultiplied [`IconRgba`] when either dimension exceeds `max_side`.
/// Returns `icon` unchanged if it already fits within `max_side × max_side`.
pub(crate) fn downscale_icon_rgba(icon: IconRgba, max_side: u32) -> IconRgba {
    if max_side == 0 || (icon.width <= max_side && icon.height <= max_side) {
        return icon;
    }
    let src_w = icon.width.max(1);
    let src_h = icon.height.max(1);
    let (dst_w, dst_h) = if src_w >= src_h {
        let h = ((src_h as f32 * max_side as f32) / src_w as f32)
            .round()
            .max(1.0) as u32;
        (max_side, h)
    } else {
        let w = ((src_w as f32 * max_side as f32) / src_h as f32)
            .round()
            .max(1.0) as u32;
        (w, max_side)
    };

    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
    let scale_x = src_w as f32 / dst_w as f32;
    let scale_y = src_h as f32 / dst_h as f32;

    for dy in 0..dst_h {
        let sy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (src_h - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = sy - y0 as f32;

        for dx in 0..dst_w {
            let sx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (src_w - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = sx - x0 as f32;

            let i00 = ((y0 * src_w + x0) * 4) as usize;
            let i10 = ((y0 * src_w + x1) * 4) as usize;
            let i01 = ((y1 * src_w + x0) * 4) as usize;
            let i11 = ((y1 * src_w + x1) * 4) as usize;
            let dst_i = ((dy * dst_w + dx) * 4) as usize;

            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            for c in 0..4 {
                let v = icon.pixels[i00 + c] as f32 * w00
                    + icon.pixels[i10 + c] as f32 * w10
                    + icon.pixels[i01 + c] as f32 * w01
                    + icon.pixels[i11 + c] as f32 * w11;
                out[dst_i + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    IconRgba {
        width: dst_w,
        height: dst_h,
        pixels: out,
    }
}

/// Resolves the `explorer.exe` `ToolbarWindow32` button hosting `item`: the pair recorded at
/// enumeration time when present, otherwise a live `ToolbarWindow32` lookup by
/// `(owner_hwnd, uid)`. Returns `(toolbar_hwnd, idCommand)`.
pub fn locate_tray_toolbar_button(item: &TrayIconEntry) -> Option<(isize, u32)> {
    if item.source_toolbar_hwnd != 0 && item.toolbar_command_id != 0 {
        let tb = HWND(item.source_toolbar_hwnd as *mut c_void);
        if unsafe { IsWindow(Some(tb)) }.as_bool() {
            return Some((item.source_toolbar_hwnd, item.toolbar_command_id));
        }
    }
    let meta = probe_toolbar_metadata(item.hwnd, item.uid)?;
    if meta.source_toolbar_hwnd == 0 || meta.toolbar_command_id == 0 {
        return None;
    }
    Some((meta.source_toolbar_hwnd, meta.toolbar_command_id))
}

/// Delay before the temporarily cleared `TBSTATE_HIDDEN` bit is restored after a relayed click.
pub const TRAY_UIPI_RELAY_STATE_RESTORE_MS: u64 = 60;

/// Relays a tray click into an elevated (UIPI-isolated) owner by driving **explorer.exe's own**
/// `ToolbarWindow32` button for that icon: explorer (Medium IL, with shell tray privileges)
/// then notifies the owner exactly as it would for a physical taskbar click.
///
/// 1. `TB_GETSTATE` — if `TBSTATE_HIDDEN` is set, temporarily clear it (`TB_SETSTATE`) because
///    `ToolbarWindow32` skips hidden buttons during hit testing.
/// 2. `TB_COMMANDTOINDEX` + `TB_GETITEMRECT` through a cross-process `RECT` buffer (with a
///    `TB_AUTOSIZE` nudge when the rect is empty) to obtain the button's client-space center.
/// 3. `WM_LBUTTONDOWN/UP` or `WM_RBUTTONDOWN/UP` at that point posted to the toolbar.
/// 4. `60 ms` later the original `fsState` is restored when the hidden bit had been cleared.
///
/// Returns `Ok(true)` when the mouse messages were posted, `Ok(false)` when the icon has no
/// reachable toolbar button; never launches anything and never shows a substitute menu.
pub fn relay_tray_click_via_explorer_toolbar(
    item: &TrayIconEntry,
    kind: TrayClickKind,
) -> Result<bool> {
    let Some((toolbar_raw, cmd_id)) = locate_tray_toolbar_button(item) else {
        return Ok(false);
    };
    let toolbar = HWND(toolbar_raw as *mut c_void);
    if toolbar_raw == 0 || !unsafe { IsWindow(Some(toolbar)) }.as_bool() {
        return Ok(false);
    }
    let mut explorer_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(toolbar, Some(&mut explorer_pid));
    }
    if explorer_pid == 0 || explorer_pid == unsafe { GetCurrentProcessId() } {
        return Ok(false);
    }
    let process = OwnedHandle::open_process(
        PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE | PROCESS_QUERY_LIMITED_INFORMATION,
        false,
        explorer_pid,
    )?;

    let send = |msg: u32, wp: usize, lp: isize| -> Option<usize> {
        let mut res: usize = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                toolbar,
                msg,
                WPARAM(wp),
                LPARAM(lp),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                40,
                Some(&mut res),
            )
        };
        (ok.0 != 0).then_some(res)
    };

    // 1. Button state (hidden buttons are skipped by ToolbarWindow32 hit testing).
    let fs_state = send(TB_GETSTATE, cmd_id as usize, 0).map_or(0u8, |r| r as u8);
    let clear_hidden = (fs_state & TBSTATE_HIDDEN as u8) != 0;
    if clear_hidden {
        let _ = send(
            TB_SETSTATE,
            cmd_id as usize,
            (fs_state & !TBSTATE_HIDDEN as u8) as isize,
        );
    }

    // 2. Button rect through explorer's address space.
    let remote = match RemoteAllocGuard::alloc(process.0, size_of::<RECT>()) {
        Some(g) => g,
        None => return Ok(false),
    };
    let read_item_rect = || -> Option<RECT> {
        let idx = send(TB_COMMANDTOINDEX, cmd_id as usize, 0)?;
        let blank = RECT::default();
        unsafe {
            let _ = WriteProcessMemory(
                process.0,
                remote.ptr,
                &blank as *const RECT as *const c_void,
                size_of::<RECT>(),
                None,
            );
        }
        send(TB_GETITEMRECT, idx, remote.ptr as isize)?;
        let mut out = RECT::default();
        let mut read_bytes: usize = 0;
        unsafe {
            let _ = ReadProcessMemory(
                process.0,
                remote.ptr,
                &mut out as *mut RECT as *mut c_void,
                size_of::<RECT>(),
                Some(&mut read_bytes),
            );
        }
        (read_bytes == size_of::<RECT>()).then_some(out)
    };
    let non_empty = |r: &RECT| r.right > r.left && r.bottom > r.top;
    let mut rect = read_item_rect().filter(|r| non_empty(r));
    if rect.is_none() {
        let _ = send(TB_AUTOSIZE, 0, 0);
        rect = read_item_rect().filter(|r| non_empty(r));
    }
    let Some(rect) = rect else {
        drop(remote);
        if clear_hidden {
            let _ = send(TB_SETSTATE, cmd_id as usize, fs_state as isize);
        }
        return Ok(false);
    };
    drop(remote);

    let bx = (rect.left + rect.right) / 2;
    let by = (rect.top + rect.bottom) / 2;
    let btn_lp = make_dword(bx as i16 as u16, by as i16 as u16) as usize as isize;

    // 3. Physical click into explorer's toolbar.
    let posted = unsafe {
        match kind {
            TrayClickKind::LeftClick | TrayClickKind::DoubleClick => {
                let down = PostMessageW(
                    Some(toolbar),
                    WM_LBUTTONDOWN,
                    WPARAM(MK_LBUTTON_FLAG),
                    LPARAM(btn_lp),
                )
                .is_ok();
                let up =
                    PostMessageW(Some(toolbar), WM_LBUTTONUP, WPARAM(0), LPARAM(btn_lp)).is_ok();
                down && up
            }
            TrayClickKind::RightClick => {
                let down = PostMessageW(
                    Some(toolbar),
                    WM_RBUTTONDOWN,
                    WPARAM(MK_RBUTTON_FLAG),
                    LPARAM(btn_lp),
                )
                .is_ok();
                let up =
                    PostMessageW(Some(toolbar), WM_RBUTTONUP, WPARAM(0), LPARAM(btn_lp)).is_ok();
                down && up
            }
        }
    };

    // 4. Restore the original button state (hidden bit included) once the click settled.
    if clear_hidden {
        let _ = thread::Builder::new()
            .name("shell-win32-tray-relay-restore".into())
            .spawn(move || {
                thread::sleep(Duration::from_millis(TRAY_UIPI_RELAY_STATE_RESTORE_MS));
                let tb = HWND(toolbar_raw as *mut c_void);
                if unsafe { IsWindow(Some(tb)) }.as_bool() {
                    let mut res: usize = 0;
                    unsafe {
                        let _ = SendMessageTimeoutW(
                            tb,
                            TB_SETSTATE,
                            WPARAM(cmd_id as usize),
                            LPARAM(fs_state as isize),
                            SMTO_ABORTIFHUNG,
                            40,
                            Some(&mut res),
                        );
                    }
                }
            });
    }

    crate::logger::log_info(format!(
        "tray click relayed via explorer ToolbarWindow32 id={} kind={:?} toolbar=0x{:x} cmd={} btn=({}, {}) hidden_cleared={} posted={}",
        item.id, kind, toolbar_raw, cmd_id, bx, by, clear_hidden, posted
    ));
    Ok(posted)
}

// ---------------------------------------------------------------------------
// Tier 0: ToolbarWindow32 Cross-Process Enumeration
// ---------------------------------------------------------------------------

/// Cached cross-process `explorer.exe` handle + remote `TBBUTTON` allocation reused across polls
/// as long as `explorer.exe`'s PID remains unchanged.
///
/// Field drop order is load-bearing: `remote_btn` (`VirtualFreeEx`) MUST drop BEFORE `_process`
/// (`CloseHandle`).
struct CachedExplorerRemote {
    pid: u32,
    remote_btn: RemoteAllocGuard,
    _process: OwnedHandle,
}

// SAFETY: `HANDLE` and the remote `explorer.exe` virtual memory address are opaque kernel
// identifiers; `RemoteAllocGuard` + `OwnedHandle` drop safely (`VirtualFreeEx` -> `CloseHandle`).
unsafe impl Send for CachedExplorerRemote {}

impl CachedExplorerRemote {
    fn acquire_for_pid(cache: &mut Option<Self>, pid: u32) -> Option<(&HANDLE, *mut c_void)> {
        let reuse = cache.as_ref().is_some_and(|c| c.pid == pid);
        if !reuse {
            *cache = None;
            let process = OwnedHandle::open_process(
                PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )
            .ok()?;
            let alloc_bytes = size_of::<TBBUTTON>().max(size_of::<TbButton32>());
            let remote_btn = RemoteAllocGuard::alloc(process.0, alloc_bytes)?;
            *cache = Some(Self {
                pid,
                remote_btn,
                _process: process,
            });
        }
        cache.as_ref().map(|c| (&c._process.0, c.remote_btn.ptr))
    }
}

/// 32-bit `TBBUTTON` layout for WoW64 `ToolbarWindow32` compatibility (20 bytes).
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct TbButton32 {
    i_bitmap: i32,
    id_command: i32,
    fs_state: u8,
    fs_style: u8,
    b_reserved: [u8; 2],
    dw_data: u32,
    i_string: i32,
}

/// 32-bit `TRAYDATA` stored in `TbButton32::dw_data` inside a 32-bit toolbar host (24 bytes).
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct TrayData32 {
    hwnd: u32,
    u_id: u32,
    u_callback_message: u32,
    dw_state: u32,
    u_version: u32,
    h_icon: u32,
}

/// 64-bit `TRAYDATA` stored in `TBBUTTON::dwData` inside `explorer.exe`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub(super) struct TrayData64 {
    pub(super) hwnd: u64,
    pub(super) u_id: u32,
    pub(super) u_callback_message: u32,
    pub(super) dw_state: u32,
    pub(super) u_version: u32,
    pub(super) h_icon: u64,
}

/// Extracts the `NOTIFYICON_VERSION_*` protocol version (`0`, `3`, or `4`) from 64-bit
/// `TRAYDATA`'s `(dw_state, u_version)` fields.
///
/// On 64-bit Windows `ToolbarWindow32`, offset `+16` (`dw_state`) carries `NIS_HIDDEN` (`1`) /
/// `NIS_SHAREDICON` (`2`) while offset `+20` (`u_version`) carries `0`, `NOTIFYICON_VERSION` (`3`),
/// or `NOTIFYICON_VERSION_4` (`4`).
#[inline]
pub(crate) fn parse_traydata_version(dw_state: u32, u_version: u32) -> u32 {
    if u_version == NOTIFYICON_VERSION_3 || u_version == NOTIFYICON_VERSION_4 {
        u_version
    } else if u_version == 0 && dw_state == NOTIFYICON_VERSION_4 {
        NOTIFYICON_VERSION_4
    } else {
        0
    }
}

/// One `ToolbarWindow32` tray container discovered under `Shell_TrayWnd` / `NotifyIconOverflowWindow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundTrayToolbar {
    pub hwnd: HWND,
    pub container: TrayToolbarContainer,
    /// Ancestor chain (root first), e.g.
    /// `Shell_TrayWnd > TrayNotifyWnd > SysPager > ToolbarWindow32`.
    pub ancestry: String,
}

struct TrayToolbarEnumCtx {
    found: Vec<(HWND, String)>,
}

/// Builds the full ancestor class chain of `hwnd` (root first, including `hwnd` itself).
fn window_class_ancestry(hwnd: HWND) -> String {
    let mut chain: Vec<String> = vec![read_hwnd_class(hwnd)];
    let mut cur = hwnd;
    // Guard against pathological cycles; real Win32 parent chains here are <= 6 deep.
    for _ in 0..16 {
        let Ok(parent) = (unsafe { GetParent(cur) }) else {
            break;
        };
        if parent.0.is_null() || parent == cur {
            break;
        }
        chain.push(read_hwnd_class(parent));
        cur = parent;
    }
    chain.reverse();
    chain.join(" > ")
}

unsafe extern "system" fn collect_tray_toolbar_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut TrayToolbarEnumCtx) };
    if read_hwnd_class(hwnd) == "ToolbarWindow32" {
        ctx.found.push((hwnd, window_class_ancestry(hwnd)));
    }
    BOOL(1)
}

/// Maps a `ToolbarWindow32` ancestor chain onto its tray container kind. `None` for toolbars that
/// live outside both `Shell_TrayWnd` and `NotifyIconOverflowWindow` (never tray icon hosts).
///
/// Any-depth fallbacks on Win11 22H2+ XAML hosts are classified as `TrayNotifyDirect`; buttons
/// inside non-tray toolbars fail `TRAYDATA` validation (`IsWindow` on the decoded owner) and are
/// reported as `DeadOwnerHwnd` rather than silently dropped.
pub fn classify_tray_toolbar_ancestry(ancestry: &str) -> Option<TrayToolbarContainer> {
    if ancestry.contains("NotifyIconOverflowWindow") {
        Some(TrayToolbarContainer::OverflowWindow)
    } else if ancestry.contains("SysPager") {
        Some(TrayToolbarContainer::SysPagerPromoted)
    } else if ancestry.contains("TrayNotifyWnd") || ancestry.contains("Shell_TrayWnd") {
        Some(TrayToolbarContainer::TrayNotifyDirect)
    } else {
        None
    }
}

/// Discovers **every** `ToolbarWindow32` descendant (any nesting depth) under Explorer's primary
/// `Shell_TrayWnd` and under `NotifyIconOverflowWindow` via `EnumChildWindows`, classifying each
/// container by ancestry so no Win11 22H2+ intermediate host layer is ever skipped:
/// 1. `Shell_TrayWnd` -> `TrayNotifyWnd` -> `SysPager` -> ... -> `ToolbarWindow32` (`SysPagerPromoted`)
/// 2. `Shell_TrayWnd` -> `TrayNotifyWnd` -> ... -> `ToolbarWindow32` (`TrayNotifyDirect`)
/// 3. `NotifyIconOverflowWindow` -> ... -> `ToolbarWindow32` (`OverflowWindow`)
///
/// Results are ordered by merge priority (`SysPagerPromoted`, `TrayNotifyDirect`, `OverflowWindow`)
/// then by `HWND` so raw enumeration order is deterministic.
pub fn find_tray_toolbars_detailed() -> Vec<FoundTrayToolbar> {
    let mut found: Vec<FoundTrayToolbar> = Vec::new();
    let push_all = |out: &mut Vec<FoundTrayToolbar>, discovered: Vec<(HWND, String)>| {
        for (hwnd, ancestry) in discovered {
            let Some(container) = classify_tray_toolbar_ancestry(&ancestry) else {
                continue;
            };
            if hwnd.0.is_null() || out.iter().any(|f| f.hwnd == hwnd) {
                continue;
            }
            out.push(FoundTrayToolbar {
                hwnd,
                container,
                ancestry,
            });
        }
    };

    unsafe {
        // Explorer's own `Shell_TrayWnd` (never our transparent `Shell_TrayWnd` proxy, which lives in
        // this process and is filtered by `find_explorer_primary_tray_hwnd`).
        let primary_tray = find_explorer_primary_tray_hwnd().or_else(|| {
            let h = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
            if h.0.is_null() {
                return None;
            }
            let mut pid: u32 = 0;
            let _ = GetWindowThreadProcessId(h, Some(&mut pid));
            (pid != 0 && pid != GetCurrentProcessId()).then_some(h)
        });
        if let Some(tray) = primary_tray {
            let mut ctx = TrayToolbarEnumCtx { found: Vec::new() };
            let _ = EnumChildWindows(
                Some(tray),
                Some(collect_tray_toolbar_windows_proc),
                LPARAM(&mut ctx as *mut TrayToolbarEnumCtx as isize),
            );
            push_all(&mut found, std::mem::take(&mut ctx.found));
        }

        if let Ok(overflow) = FindWindowW(w!("NotifyIconOverflowWindow"), PCWSTR::null())
            && !overflow.0.is_null()
        {
            let mut ctx = TrayToolbarEnumCtx { found: Vec::new() };
            let _ = EnumChildWindows(
                Some(overflow),
                Some(collect_tray_toolbar_windows_proc),
                LPARAM(&mut ctx as *mut TrayToolbarEnumCtx as isize),
            );
            push_all(&mut found, std::mem::take(&mut ctx.found));
        }
    }
    found.sort_by_key(|f| (std::cmp::Reverse(f.container.priority()), f.hwnd.0 as isize));
    found
}

fn read_remote_utf16(process: HANDLE, remote_addr: usize, max_chars: usize) -> String {
    if remote_addr <= 0xFFFF || max_chars == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; max_chars];
    let byte_len = buf.len() * size_of::<u16>();
    let mut read_bytes: usize = 0;
    let ok = unsafe {
        ReadProcessMemory(
            process,
            remote_addr as *const c_void,
            buf.as_mut_ptr() as *mut c_void,
            byte_len,
            Some(&mut read_bytes),
        )
    };
    if ok.is_err() || read_bytes < 2 {
        return String::new();
    }
    let chars = (read_bytes / 2).min(buf.len());
    let nul = buf[..chars].iter().position(|&c| c == 0).unwrap_or(chars);
    String::from_utf16_lossy(&buf[..nul])
}

/// Normalizes a raw 64-bit `TRAYDATA.hwnd` as read from `explorer.exe` down to its low 32 significant
/// bits (`HWND((raw as u32) as usize)`). USER handles are 32-bit even on x64; the upper half may
/// carry WOW64 thunk garbage or sign-extension that makes `IsWindow` reject a perfectly live owner.
#[inline]
pub fn normalize_tray_owner_hwnd(raw_hwnd: u64) -> isize {
    (raw_hwnd as u32) as usize as isize
}

/// `true` when tooltip / class / executable hints identify the Windows Security Center (安全中心)
/// notification icon, which must survive every `explorer.exe`-owned filter.
pub fn is_security_center_hint(tooltip: &str, class_name: &str, exe_file_name_lower: &str) -> bool {
    let hay = format!(
        "{}\n{}\n{}",
        tooltip.to_ascii_lowercase(),
        class_name.to_ascii_lowercase(),
        exe_file_name_lower
    );
    [
        "securityhealth",
        "windows security",
        "security center",
        "securitycenter",
        "wscsvc",
        "安全中心",
    ]
    .iter()
    .any(|needle| hay.contains(needle))
}

/// `true` when tooltip / class hints identify the Explorer-hosted Bluetooth notification icon.
pub fn is_bluetooth_hint(tooltip: &str, class_name: &str) -> bool {
    let hay = format!(
        "{}\n{}",
        tooltip.to_ascii_lowercase(),
        class_name.to_ascii_lowercase()
    );
    hay.contains("bluetooth") || hay.contains("蓝牙")
}

/// Pure visibility classifier for one raw `ToolbarWindow32` tray button (no Win32, unit-testable).
/// Returns `Some(reason)` when the button must be dropped and `None` when it must be **kept**.
///
/// Precedence:
/// 1. `!hwnd_valid` -> `DeadOwnerHwnd`; `owner_hwnd == 0` -> `NullOwnerHwnd`;
/// 2. `(dw_state & NIS_HIDDEN_FLAG) != 0` -> `NisHidden` (the only authoritative "app hid its
///    own icon" signal, `TRAYDATA` offset `16..20`);
/// 3. `h_icon == 0 && (fs_state & TBSTATE_HIDDEN_FLAG) != 0` -> `EmptyPlaceholderSlot`;
/// 4. `explorer.exe` owner: `TBSTATE_HIDDEN` -> `ExplorerInternalHidden` unless Bluetooth / Security
///    Center; non-hidden -> `ExplorerChrome` unless allowlisted (Bluetooth / Safely Remove
///    Hardware / Security Center). These are already rendered by our native status area;
/// 5. our own `shell-app.exe` -> `SelfShellApp`;
/// 6. every third-party button is kept **regardless of `TBSTATE_HIDDEN`** (Win11 22H2+ XAML hosts
///    and hidden `Shell_TrayWnd` flag live promoted / overflow icons hidden).
pub fn classify_toolbar_tray_button(facts: &TrayButtonFacts<'_>) -> Option<TrayFilterReason> {
    if !facts.hwnd_valid {
        return Some(TrayFilterReason::DeadOwnerHwnd);
    }
    if facts.owner_hwnd == 0 {
        return Some(TrayFilterReason::NullOwnerHwnd);
    }
    if facts.dw_state & NIS_HIDDEN_FLAG != 0 {
        return Some(TrayFilterReason::NisHidden);
    }
    if facts.h_icon == 0 && (facts.fs_state & TBSTATE_HIDDEN_FLAG) != 0 {
        return Some(TrayFilterReason::EmptyPlaceholderSlot);
    }
    if facts.is_self_shell_app {
        return Some(TrayFilterReason::SelfShellApp);
    }
    if facts.is_explorer_owner {
        let allowlisted = facts.is_bluetooth
            || facts.is_security_center
            || classify_explorer_allowlisted_guid(facts.reg_guid).is_some();
        if !allowlisted {
            return Some(if (facts.fs_state & TBSTATE_HIDDEN_FLAG) != 0 {
                TrayFilterReason::ExplorerInternalHidden
            } else {
                TrayFilterReason::ExplorerChrome
            });
        }
    }
    None
}

/// Decoded facts about one raw `ToolbarWindow32` tray button fed into
/// [`classify_toolbar_tray_button`] (pure, unit-testable, no Win32).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayButtonFacts<'a> {
    pub hwnd_valid: bool,
    pub owner_hwnd: isize,
    /// `TBBUTTON.fsState`.
    pub fs_state: u8,
    /// `TRAYDATA.dw_state` (offset `16..20`).
    pub dw_state: u32,
    pub h_icon: isize,
    pub is_explorer_owner: bool,
    pub is_self_shell_app: bool,
    /// Registry `IconGuid` resolved for this owner (explorer-owned allowlist decisions).
    pub reg_guid: Option<&'a str>,
    pub is_bluetooth: bool,
    pub is_security_center: bool,
}

impl Default for TrayButtonFacts<'_> {
    fn default() -> Self {
        Self {
            hwnd_valid: true,
            owner_hwnd: 0,
            fs_state: 0x04,
            dw_state: 0,
            h_icon: 0,
            is_explorer_owner: false,
            is_self_shell_app: false,
            reg_guid: None,
            is_bluetooth: false,
            is_security_center: false,
        }
    }
}

/// Result of walking one `ToolbarWindow32` container.
struct ToolbarEnumerateResult {
    items: Vec<RawToolbarTrayItem>,
    button_count: usize,
    is_wow64_host: bool,
}

/// Resolves the stable identity of a tray owner window: full executable path via
/// "OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)" + "QueryFullProcessImageNameW" (never
/// "PROCESS_QUERY_INFORMATION | PROCESS_VM_READ", which elevated / PPL processes deny), falling back
/// to the permission-free "GetClassNameW(owner_hwnd)` as ""class:<WindowClass>"`.
fn resolve_tray_owner_identity(
    owner_pid: u32,
    owner_hwnd: HWND,
    pid_exe_cache: &mut HashMap<u32, String>,
) -> (String, TrayIdentityKind, String) {
    let class_name = read_hwnd_class(owner_hwnd);
    let mut exe_path = String::new();
    if owner_pid != 0 {
        exe_path = pid_exe_cache
            .entry(owner_pid)
            .or_insert_with(|| {
                crate::window_tracker::query_process_exe_and_aumid(owner_pid)
                    .0
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .clone();
    }
    if !exe_path.is_empty() {
        (exe_path, TrayIdentityKind::ExePath, class_name)
    } else if !class_name.is_empty() {
        (
            format!("{TRAY_CLASS_IDENTITY_PREFIX}{class_name}"),
            TrayIdentityKind::WindowClass,
            class_name,
        )
    } else {
        (String::new(), TrayIdentityKind::None, class_name)
    }
}

/// Ratio of non-transparent pixels (`alpha > 0`) inside a premultiplied icon; `0.0` when `None`.
pub fn icon_opaque_ratio(icon: Option<&IconRgba>) -> f32 {
    let Some(icon) = icon else {
        return 0.0;
    };
    let total = (icon.width as usize).saturating_mul(icon.height as usize);
    if total == 0 || icon.pixels.len() < total * 4 {
        return 0.0;
    }
    let opaque = icon
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[3] > 0)
        .count();
    opaque as f32 / total as f32
}

#[allow(clippy::too_many_arguments)]
fn enumerate_single_toolbar_cached(
    tb_hwnd: HWND,
    container: TrayToolbarContainer,
    explorer_pid: Option<u32>,
    reg_records: &[NotifyIconRegRecord],
    explorer_remote: &mut Option<CachedExplorerRemote>,
    icon_cache: &mut HashMap<ToolbarIconFingerprint, Option<IconRgba>>,
    active_fingerprints: &mut HashSet<ToolbarIconFingerprint>,
    pid_exe_cache: &mut HashMap<u32, String>,
    icon_target_px: u32,
    decode_icons: bool,
    mut diag: Option<&mut Vec<TrayButtonDiag>>,
) -> ToolbarEnumerateResult {
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(tb_hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return ToolbarEnumerateResult {
            items: Vec::new(),
            button_count: 0,
            is_wow64_host: false,
        };
    }

    let mut raw_count: usize = 0;
    let count_ok = unsafe {
        SendMessageTimeoutW(
            tb_hwnd,
            TB_BUTTONCOUNT,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            40,
            Some(&mut raw_count),
        )
    };
    if count_ok.0 == 0 || raw_count == 0 {
        return ToolbarEnumerateResult {
            items: Vec::new(),
            button_count: 0,
            is_wow64_host: false,
        };
    }
    let count = raw_count.min(MAX_TOOLBAR_BUTTONS);

    let Some((process_ref, remote_ptr)) = CachedExplorerRemote::acquire_for_pid(explorer_remote, pid)
    else {
        return ToolbarEnumerateResult {
            items: Vec::new(),
            button_count: count,
            is_wow64_host: false,
        };
    };
    let process_h = *process_ref;

    let mut is_wow64 = BOOL(0);
    let use_32bit = unsafe { IsWow64Process(process_h, &mut is_wow64) }.is_ok() && is_wow64.as_bool();

    let mut out = Vec::new();
    let mut rpm_failed = false;
    for idx in 0..count {
        let mut res: usize = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                tb_hwnd,
                TB_GETBUTTON,
                WPARAM(idx),
                LPARAM(remote_ptr as isize),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                40,
                Some(&mut res),
            )
        };
        if ok.0 == 0 || res == 0 {
            continue;
        }

        let (i_bitmap, fs_state, dw_data_addr, i_string, id_command): (i32, u8, usize, isize, i32) =
            if use_32bit {
            let mut btn32 = TbButton32::default();
            let mut read_bytes: usize = 0;
            let read_btn = unsafe {
                ReadProcessMemory(
                    process_h,
                    remote_ptr,
                    &mut btn32 as *mut TbButton32 as *mut c_void,
                    size_of::<TbButton32>(),
                    Some(&mut read_bytes),
                )
            };
            if read_btn.is_err() || read_bytes < size_of::<TbButton32>() || btn32.dw_data == 0 {
                if read_btn.is_err() {
                    rpm_failed = true;
                }
                continue;
            }
            (
                btn32.i_bitmap,
                btn32.fs_state,
                btn32.dw_data as usize,
                btn32.i_string as isize,
                btn32.id_command,
            )
        } else {
            let mut btn = TBBUTTON::default();
            let mut read_bytes: usize = 0;
            let read_btn = unsafe {
                ReadProcessMemory(
                    process_h,
                    remote_ptr,
                    &mut btn as *mut TBBUTTON as *mut c_void,
                    size_of::<TBBUTTON>(),
                    Some(&mut read_bytes),
                )
            };
            if read_btn.is_err() || read_bytes < size_of::<TBBUTTON>() || btn.dwData == 0 {
                if read_btn.is_err() {
                    rpm_failed = true;
                }
                continue;
            }
            (
                btn.iBitmap,
                btn.fsState,
                btn.dwData,
                btn.iString,
                btn.idCommand,
            )
        };

        // NOTE: no `TBSTATE_HIDDEN` early-out here — Win11 22H2+ XAML hosts flag live buttons hidden.
        let (raw_owner_hwnd, u_id, u_callback_message, dw_state, u_version, raw_hicon): (
            u64,
            u32,
            u32,
            u32,
            u32,
            u64,
        ) = if use_32bit {
            let mut data32 = TrayData32::default();
            let mut data_read: usize = 0;
            let read_data = unsafe {
                ReadProcessMemory(
                    process_h,
                    dw_data_addr as *const c_void,
                    &mut data32 as *mut TrayData32 as *mut c_void,
                    size_of::<TrayData32>(),
                    Some(&mut data_read),
                )
            };
            if read_data.is_err() || data_read < size_of::<TrayData32>() || data32.hwnd == 0 {
                if read_data.is_err() {
                    rpm_failed = true;
                }
                continue;
            }
            (
                data32.hwnd as u64,
                data32.u_id,
                data32.u_callback_message,
                data32.dw_state,
                data32.u_version,
                data32.h_icon as u64,
            )
        } else {
            let mut data = TrayData64::default();
            let mut data_read: usize = 0;
            let read_data = unsafe {
                ReadProcessMemory(
                    process_h,
                    dw_data_addr as *const c_void,
                    &mut data as *mut TrayData64 as *mut c_void,
                    size_of::<TrayData64>(),
                    Some(&mut data_read),
                )
            };
            if read_data.is_err() || data_read < size_of::<TrayData64>() || data.hwnd == 0 {
                if read_data.is_err() {
                    rpm_failed = true;
                }
                continue;
            }
            (
                data.hwnd,
                data.u_id,
                data.u_callback_message,
                data.dw_state,
                data.u_version,
                data.h_icon,
            )
        };

        // Low-32-bit normalization kills WOW64 / sign-extension garbage in the high half.
        let target_hwnd = normalize_tray_owner_hwnd(raw_owner_hwnd);
        let target_h = HWND(target_hwnd as usize as *mut c_void);
        let h_icon_raw = raw_hicon as isize;
        let hwnd_valid =
            target_hwnd != 0 && unsafe { IsWindow(Some(target_h)) }.as_bool();

        let mut owner_pid: u32 = 0;
        if hwnd_valid {
            unsafe {
                let _ = GetWindowThreadProcessId(target_h, Some(&mut owner_pid));
            }
        }
        let (exe_path, identity_kind, class_name) = if hwnd_valid {
            resolve_tray_owner_identity(owner_pid, target_h, pid_exe_cache)
        } else {
            (String::new(), TrayIdentityKind::None, String::new())
        };
        let exe_file_lower = Path::new(&exe_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let real_exe_path = (!exe_path.is_empty() && !is_class_identity(&exe_path))
            .then(|| PathBuf::from(&exe_path));

        // `TBBUTTON.iString` may be `-1` (no tooltip) or a callback-owned pointer <= 0xFFFF; an empty
        // tooltip is never a reason to drop the button.
        let tooltip = if i_string > 0 {
            sanitize_tray_tooltip(&read_remote_utf16(process_h, i_string as usize, 256))
        } else {
            String::new()
        };

        let is_explorer_owner = owner_pid != 0
            && (Some(owner_pid) == explorer_pid || exe_file_lower == "explorer.exe");
        let reg_hit = if decode_icons && !reg_records.is_empty() {
            find_matching_reg_record(reg_records, None, &exe_path, u_id)
        } else {
            None
        };
        let reg_guid = reg_hit
            .and_then(|r| normalized_guid_string(r.icon_guid.as_deref()));
        let is_bluetooth = classify_explorer_allowlisted_guid(reg_guid.as_deref())
            .is_some_and(|k| k == ExplorerAllowlistedTrayGuid::Bluetooth)
            || is_bluetooth_hint(&tooltip, &class_name);
        let is_security_center =
            is_security_center_hint(&tooltip, &class_name, &exe_file_lower);

        let classification = classify_toolbar_tray_button(&TrayButtonFacts {
            hwnd_valid,
            owner_hwnd: target_hwnd,
            fs_state,
            dw_state,
            h_icon: h_icon_raw,
            is_explorer_owner,
            is_self_shell_app: exe_file_lower == "shell-app.exe",
            reg_guid: reg_guid.as_deref(),
            is_bluetooth,
            is_security_center,
        });

        // Fingerprint `(hwnd, u_id, h_icon, i_bitmap, dw_state, tb_state)`: skip icon decode
        // completely when unchanged across polls; an `NIM_MODIFY` swap changes the fingerprint.
        let fingerprint: ToolbarIconFingerprint =
            (target_hwnd, u_id, h_icon_raw as usize, i_bitmap, dw_state, fs_state);
        active_fingerprints.insert(fingerprint);
        let icon = if !decode_icons {
            None
        } else if let Some(cached) = icon_cache.get(&fingerprint) {
            cached.clone()
        } else {
            let decoded = decode_hicon_with_fallback(
                if h_icon_raw != 0 {
                    HICON(h_icon_raw as usize as *mut c_void)
                } else {
                    HICON::default()
                },
                target_hwnd,
                real_exe_path.as_deref(),
                icon_target_px,
            )
            .map(|ic| downscale_icon_rgba(ic, icon_target_px));
            icon_cache.insert(fingerprint, decoded.clone());
            decoded
        };

        let outcome = match classification {
            Some(reason) => TrayButtonOutcome::Filtered(reason),
            None => {
                let is_promoted = default_is_promoted_for_source(
                    Some(container),
                    reg_hit.map(|r| r.is_promoted),
                );
                out.push(RawToolbarTrayItem {
                    container,
                    source_toolbar_hwnd: tb_hwnd.0 as isize,
                    toolbar_command_id: id_command.max(0) as u32,
                    owner_hwnd: target_hwnd,
                    uid: u_id,
                    callback_message: u_callback_message,
                    version: parse_traydata_version(dw_state, u_version),
                    hicon: h_icon_raw,
                    tooltip: tooltip.clone(),
                    exe_path: exe_path.clone(),
                    guid: reg_guid.clone(),
                    tb_state: fs_state,
                    hwnd_valid,
                    icon: icon.clone(),
                });
                TrayButtonOutcome::Kept { is_promoted }
            }
        };

        if let Some(diag) = diag.as_deref_mut() {
            diag.push(TrayButtonDiag {
                container,
                toolbar_hwnd: tb_hwnd.0 as isize,
                button_index: idx,
                raw_owner_hwnd,
                owner_hwnd: target_hwnd,
                hwnd_valid,
                owner_pid,
                identity_kind,
                identity: exe_path,
                class_name,
                uid: u_id,
                callback_message: u_callback_message,
                version: parse_traydata_version(dw_state, u_version),
                fs_state,
                dw_state,
                h_icon: h_icon_raw,
                tooltip,
                reg_subkey: reg_hit.map(|r| r.subkey_name.clone()),
                reg_initial_tooltip: reg_hit
                    .map(|r| r.initial_tooltip.clone())
                    .filter(|t| !t.is_empty()),
                reg_is_promoted: reg_hit.map(|r| r.is_promoted),
                icon_size: icon.as_ref().map(|ic| (ic.width, ic.height)),
                icon_opaque_ratio: icon_opaque_ratio(icon.as_ref()),
                outcome,
            });
        }
    }

    if rpm_failed {
        *explorer_remote = None;
    }

    ToolbarEnumerateResult {
        items: out,
        button_count: count,
        is_wow64_host: use_32bit,
    }
}

fn enumerate_toolbar_tray_meta_cached(
    explorer_remote: &mut Option<CachedExplorerRemote>,
    icon_cache: &mut HashMap<ToolbarIconFingerprint, Option<IconRgba>>,
    icon_target_px: u32,
    decode_icons: bool,
) -> Vec<MergedToolbarTrayItem> {
    let mut diag = Vec::new();
    enumerate_toolbar_tray_meta_cached_with_diag(
        explorer_remote,
        icon_cache,
        icon_target_px,
        decode_icons,
        Some(&mut diag),
    )
    .0
}

#[allow(clippy::too_many_arguments)]
fn enumerate_toolbar_tray_meta_cached_with_diag(
    explorer_remote: &mut Option<CachedExplorerRemote>,
    icon_cache: &mut HashMap<ToolbarIconFingerprint, Option<IconRgba>>,
    icon_target_px: u32,
    decode_icons: bool,
    mut diag: Option<&mut Vec<TrayButtonDiag>>,
) -> (Vec<MergedToolbarTrayItem>, Vec<TrayMergeReport>) {
    let toolbars = find_tray_toolbars_detailed();
    if toolbars.is_empty() {
        icon_cache.clear();
        *explorer_remote = None;
        return (Vec::new(), Vec::new());
    }
    let reg_records = if decode_icons {
        read_notify_icon_reg_metadata()
    } else {
        Vec::new()
    };
    let explorer_pid = shell_owner_pid();
    let mut raw_all = Vec::new();
    let mut active_fps = HashSet::new();
    let mut pid_exe_cache: HashMap<u32, String> = HashMap::new();
    for tb in &toolbars {
        raw_all.extend(
            enumerate_single_toolbar_cached(
                tb.hwnd,
                tb.container,
                explorer_pid,
                &reg_records,
                explorer_remote,
                icon_cache,
                &mut active_fps,
                &mut pid_exe_cache,
                icon_target_px,
                decode_icons,
                diag.as_deref_mut(),
            )
            .items,
        );
    }
    if decode_icons {
        icon_cache.retain(|fp, _| active_fps.contains(fp));
    }
    if raw_all.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let (mut merged, merges) = merge_toolbar_tray_items_with_report(raw_all, &reg_records);
    if is_windows_show_all_tray_icons_enabled() {
        for item in &mut merged {
            item.is_promoted = true;
        }
    }
    (merged, merges)
}

/// Read-only diagnostic enumeration for `shell-app --list-tray`: walks every `ToolbarWindow32`
/// container, classifies **every** raw button (kept or filtered, with reason), decodes icons with the
/// full fallback chain, resolves registry `IsPromoted` / `InitialTooltip`, and reports cross-container
/// `(normalized_hwnd, uID)` merges. Never mutates Explorer, the registry, or any work area.
pub fn diagnose_toolbar_tray_buttons(decode_icons: bool) -> TrayToolbarScanDiag {
    let started = Instant::now();
    let toolbars = find_tray_toolbars_detailed();
    let icon_target_px = query_default_tray_icon_size_px();
    let explorer_pid = shell_owner_pid();
    let reg_records = if decode_icons {
        read_notify_icon_reg_metadata()
    } else {
        Vec::new()
    };
    let mut explorer_remote: Option<CachedExplorerRemote> = None;
    let mut icon_cache: HashMap<ToolbarIconFingerprint, Option<IconRgba>> = HashMap::new();
    let mut active_fps = HashSet::new();
    let mut pid_exe_cache: HashMap<u32, String> = HashMap::new();
    let mut buttons: Vec<TrayButtonDiag> = Vec::new();
    let mut raw_all: Vec<RawToolbarTrayItem> = Vec::new();
    let mut toolbar_diags = Vec::with_capacity(toolbars.len());
    let mut explorer_toolbar_pid = None;

    for tb in &toolbars {
        let result = enumerate_single_toolbar_cached(
            tb.hwnd,
            tb.container,
            explorer_pid,
            &reg_records,
            &mut explorer_remote,
            &mut icon_cache,
            &mut active_fps,
            &mut pid_exe_cache,
            icon_target_px,
            decode_icons,
            Some(&mut buttons),
        );
        if explorer_toolbar_pid.is_none() {
            let mut pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(tb.hwnd, Some(&mut pid));
            }
            explorer_toolbar_pid = (pid != 0).then_some(pid);
        }
        toolbar_diags.push(TrayToolbarContainerDiag {
            hwnd: tb.hwnd.0 as isize,
            container: tb.container,
            ancestry: tb.ancestry.clone(),
            button_count: result.button_count,
            is_wow64_host: result.is_wow64_host,
        });
        raw_all.extend(result.items);
    }

    let (merged, merges) = merge_toolbar_tray_items_with_report(raw_all, &reg_records);
    // Mirror the merge-level rule in the report: a kept button whose (owner_hwnd, uid) is
    // TBSTATE_HIDDEN in every container was dropped by the merge.
    let mut seen_keys: HashSet<(isize, u32)> = HashSet::new();
    let mut visible_keys: HashSet<(isize, u32)> = HashSet::new();
    for b in buttons
        .iter()
        .filter(|b| matches!(b.outcome, TrayButtonOutcome::Kept { .. }))
    {
        seen_keys.insert((b.owner_hwnd, b.uid));
        if b.fs_state & TBSTATE_HIDDEN_FLAG == 0 {
            visible_keys.insert((b.owner_hwnd, b.uid));
        }
    }
    for b in buttons.iter_mut() {
        if matches!(b.outcome, TrayButtonOutcome::Kept { .. })
            && seen_keys.contains(&(b.owner_hwnd, b.uid))
            && !visible_keys.contains(&(b.owner_hwnd, b.uid))
        {
            b.outcome = TrayButtonOutcome::Filtered(TrayFilterReason::HiddenInAllContainers);
        }
    }
    // Mirror the live path (`enumerate_toolbar_tray_meta_cached_with_diag`): under the global
    // "always show all tray icons" toggle every kept button lands in Pinned.
    let show_all = is_windows_show_all_tray_icons_enabled();
    for item in &merged {
        let is_promoted = show_all || item.is_promoted;
        for b in buttons.iter_mut().filter(|b| {
            matches!(b.outcome, TrayButtonOutcome::Kept { .. })
                && b.owner_hwnd == item.owner_hwnd
                && b.uid == item.uid
        }) {
            b.outcome = TrayButtonOutcome::Kept { is_promoted };
        }
    }

    TrayToolbarScanDiag {
        explorer_pid,
        explorer_toolbar_pid,
        toolbars: toolbar_diags,
        buttons,
        merges,
        merged,
        scan_micros: started.elapsed().as_micros() as u64,
    }
}

fn enumerate_toolbar_tray_meta(decode_icons: bool) -> Vec<MergedToolbarTrayItem> {
    let mut remote = None;
    let mut cache = HashMap::new();
    enumerate_toolbar_tray_meta_cached(
        &mut remote,
        &mut cache,
        query_default_tray_icon_size_px(),
        decode_icons,
    )
}

pub(super) fn probe_toolbar_metadata(hwnd: isize, uid: u32) -> Option<MergedToolbarTrayItem> {
    enumerate_toolbar_tray_meta(false)
        .into_iter()
        .find(|m| m.owner_hwnd == hwnd && m.uid == uid)
}

/// Live 3-container enumeration across `SysPager` (`SysPagerPromoted`), `TrayNotifyWnd` direct
/// child (`TrayNotifyDirect`), and `NotifyIconOverflowWindow` (`OverflowWindow`), filtering hidden
/// and dead-HWND buttons, deduplicating strictly by `(owner_hwnd, uID)`, and enriching initial
/// `IsPromoted` & `IconGuid` from `HKCU\Control Panel\NotifyIconSettings`.
pub fn enumerate_all_toolbar_tray_items() -> Vec<MergedToolbarTrayItem> {
    enumerate_toolbar_tray_meta(true)
}

/// One-shot enumeration of system tray icons across all 3 `ToolbarWindow32` containers
/// (Win10/Win11) and `NotifyIconSettings` (Win11 22H2–25H2).
pub fn enumerate_toolbar_tray_icons() -> Vec<TrayIconEntry> {
    let merged = enumerate_all_toolbar_tray_items();
    if merged.is_empty() {
        return enumerate_notify_icon_settings();
    }
    let mut list: Vec<TrayIconEntry> = merged
        .into_iter()
        .map(MergedToolbarTrayItem::into_tray_entry)
        .collect();
    list.sort_by(|a, b| a.is_promoted.cmp(&b.is_promoted).then_with(|| a.id.cmp(&b.id)));
    list
}

// ---------------------------------------------------------------------------
// Stateful `120 ms` Lightweight Incremental Tray Sampler (`TrayScanner`)
// ---------------------------------------------------------------------------

/// One raw button sample read from `ToolbarWindow32` (`TBBUTTON` + `TRAYDATA`) prior to stateful
/// incremental decoding, `1200 ms` ghost-hold tracking, and automatic blink detection in
/// [`TrayScanner`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawToolbarSlotSample {
    pub container: TrayToolbarContainer,
    pub owner_hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub version: u32,
    pub raw_hicon: isize,
    pub i_bitmap: i32,
    pub fs_state: u8,
    pub dw_state: u32,
    pub tooltip: String,
    pub exe_path: String,
    pub guid: Option<String>,
    pub hwnd_valid: bool,
    pub is_promoted: bool,
    /// `ToolbarWindow32` HWND (owned by `explorer.exe`) hosting this icon's button, recorded at
    /// enumeration time so a UIPI-blocked (`ERROR_ACCESS_DENIED`) click can be relayed through
    /// explorer's own Medium-IL toolbar instead of being dropped.
    pub source_toolbar_hwnd: isize,
    /// `TBBUTTON.idCommand` of this icon's button inside `source_toolbar_hwnd`.
    pub toolbar_command_id: u32,
}

impl Default for RawToolbarSlotSample {
    fn default() -> Self {
        Self {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: 0,
            uid: 0,
            callback_message: 0,
            version: 0,
            raw_hicon: 0,
            i_bitmap: 0,
            fs_state: 0x04, // TBSTATE_ENABLED
            dw_state: 0,
            tooltip: String::new(),
            exe_path: String::new(),
            guid: None,
            hwnd_valid: true,
            is_promoted: false,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        }
    }
}

/// Incremental poll result produced by [`TrayScanner::poll_live`] or
/// [`TrayScanner::poll_with_snapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayPollResult {
    /// Current live tray slots in stable in-place order (including `IntentionalBlank` and active
    /// `<= 1200 ms` ghost-held slots with `is_blank_frame == true` and `is_visible == true`).
    pub entries: Vec<TrayIconEntry>,
    /// `true` iff any slot's `frame_revision`, `is_blinking`, `is_blank_frame`, metadata, or
    /// slot membership changed compared to the previous poll (`false` => `0 fps` idle).
    pub has_visual_change: bool,
    /// Slots whose `frame_revision` incremented during this poll: `(runtime_key, new_revision)`.
    pub changed_revisions: Vec<(TrayRuntimeKey, u64)>,
    /// Slots whose `is_blinking` state flipped during this poll: `(runtime_key, is_blinking)`.
    pub blinking_changes: Vec<(TrayRuntimeKey, bool)>,
    /// Slots permanently evicted during this poll (dead `!IsWindow` HWND or `> 1200 ms` ghost hold).
    pub removed_slots: Vec<TrayRuntimeKey>,
    /// Number of live GDI `HICON` decode invocations executed during this poll (`0` when idle).
    pub gdi_decode_count: usize,
    /// Number of Stage C fallback decodes executed during this poll (`0` on `IntentionalBlank`/idle).
    pub stage_c_fallback_count: usize,
}

/// Sliding-window blink detector shared by [`TrayScanner`] (`ToolbarWindow32`) and `TrayState`
/// (`Shell_TrayWnd` `WM_COPYDATA` proxy on Win11 26100+).
///
/// - `>= 2` `frame_hash` transitions within [`TRAY_BLINK_WINDOW_MS`] (`1600 ms`) => `is_blinking = true`.
/// - No `frame_hash` change for [`TRAY_BLINK_IDLE_CLEAR_MS`] (`2200 ms`) OR user click => `is_blinking = false`.
#[derive(Debug, Clone, Default)]
pub(super) struct TrayBlinkTracker {
    pub(super) transition_timestamps: VecDeque<u64>,
    pub(super) last_transition_ms: Option<u64>,
    pub(super) is_blinking: bool,
}

impl TrayBlinkTracker {
    pub(super) fn prune_window(&mut self, now_ms: u64) {
        while let Some(&front) = self.transition_timestamps.front() {
            if now_ms.saturating_sub(front) > TRAY_BLINK_WINDOW_MS {
                self.transition_timestamps.pop_front();
            } else {
                break;
            }
        }
    }

    /// Records a real `frame_hash` change at `now_ms`. Returns `Some(true)` if `is_blinking`
    /// flipped from `false` -> `true`.
    pub(super) fn record_transition(&mut self, now_ms: u64) -> Option<bool> {
        self.transition_timestamps.push_back(now_ms);
        self.last_transition_ms = Some(now_ms);
        self.prune_window(now_ms);
        if self.transition_timestamps.len() >= 2 && !self.is_blinking {
            self.is_blinking = true;
            return Some(true);
        }
        None
    }

    /// Advances idle expiration at `now_ms`. Returns `Some(false)` if `is_blinking` flipped from
    /// `true` -> `false`.
    pub(super) fn sweep_idle(&mut self, now_ms: u64) -> Option<bool> {
        self.prune_window(now_ms);
        if self.is_blinking {
            let expired = self
                .last_transition_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= TRAY_BLINK_IDLE_CLEAR_MS);
            if expired {
                self.is_blinking = false;
                self.transition_timestamps.clear();
                return Some(false);
            }
        }
        None
    }

    /// Immediately clears blinking on user left/right click. Returns `true` if previously blinking.
    pub(super) fn clear_on_click(&mut self) -> bool {
        self.transition_timestamps.clear();
        self.last_transition_ms = None;
        let was = self.is_blinking;
        self.is_blinking = false;
        was
    }
}

#[derive(Debug, Clone)]
struct TraySlotState {
    key: TrayRuntimeKey,
    id: String,
    container: TrayToolbarContainer,
    callback_message: u32,
    version: u32,
    tooltip: String,
    exe_path: String,
    guid: Option<String>,
    is_promoted: bool,
    last_raw_hicon: isize,
    last_i_bitmap: i32,
    last_dw_state: u32,
    has_ever_had_visible_icon: bool,
    ghost_hold_since_ms: Option<u64>,
    absent_in_prev_poll: bool,
    current_icon: Option<IconRgba>,
    is_blank_frame: bool,
    last_frame_hash: u64,
    frame_revision: u64,
    last_decoded_at_ms: u64,
    blink: TrayBlinkTracker,
    source_toolbar_hwnd: isize,
    toolbar_command_id: u32,
}

impl TraySlotState {
    fn to_entry(&self) -> TrayIconEntry {
        TrayIconEntry {
            id: self.id.clone(),
            hwnd: self.key.0,
            uid: self.key.1,
            callback_message: self.callback_message,
            version: self.version,
            exe_name: self.exe_path.clone(),
            tooltip: self.tooltip.clone(),
            icon: self.current_icon.clone(),
            guid: self.guid.clone(),
            is_visible: true,
            is_promoted: self.is_promoted,
            frame_hash: self.last_frame_hash,
            frame_revision: self.frame_revision,
            is_blank_frame: self.is_blank_frame,
            is_blinking: self.blink.is_blinking,
            source_toolbar_hwnd: self.source_toolbar_hwnd,
            toolbar_command_id: self.toolbar_command_id,
        }
    }

    fn apply_frame_transition(
        &mut self,
        new_icon: Option<IconRgba>,
        new_is_blank: bool,
        new_hash: u64,
        now_ms: u64,
        changed_revisions: &mut Vec<(TrayRuntimeKey, u64)>,
        blinking_changes: &mut Vec<(TrayRuntimeKey, bool)>,
    ) {
        self.current_icon = new_icon;
        self.is_blank_frame = new_is_blank;
        if new_hash != self.last_frame_hash {
            self.last_frame_hash = new_hash;
            self.frame_revision = self.frame_revision.saturating_add(1);
            changed_revisions.push((self.key, self.frame_revision));
            if let Some(flipped) = self.blink.record_transition(now_ms) {
                blinking_changes.push((self.key, flipped));
            }
        }
    }
}

/// Stateful `120 ms` lightweight incremental System Tray sampler.
///
/// - Persists and reuses the opened `explorer.exe` process `HANDLE`
///   (`PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_QUERY_LIMITED_INFORMATION`) via RAII
///   `CachedExplorerRemote`, reopening only on PID change or `ReadProcessMemory` error.
/// - Performs `0` GDI allocations when `(raw_hicon, i_bitmap, dw_state)` are unchanged and no
///   active-blink `360 ms` recheck is due.
/// - Implements the 3-state [`TrayIconFrame`] decoder (`Visible` / `IntentionalBlank` /
///   `InvalidOrMissing`), blocking Stage C fallback on `IntentionalBlank`, enforcing the
///   `1200 ms` In-Place Ghost Hold on `NIS_HIDDEN` / `InvalidOrMissing` / transient absence after
///   a slot has been visible, and tracking automatic `is_blinking` state (`>= 2` switches in
///   `1.6 s` -> `true`; `2.2 s` idle or click -> `false`).
pub struct TrayScanner {
    icon_target_px: u32,
    explorer_remote: Option<CachedExplorerRemote>,
    cached_reg_records: Vec<NotifyIconRegRecord>,
    last_reg_refresh_ms: u64,
    pid_exe_cache: HashMap<u32, String>,
    slots: HashMap<TrayRuntimeKey, TraySlotState>,
    slot_order: Vec<TrayRuntimeKey>,
    last_committed_entries: Vec<TrayIconEntry>,
    pending_blinking_clears: Vec<TrayRuntimeKey>,
}

impl TrayScanner {
    /// Creates a new incremental tray scanner targeting `icon_target_px` (clamped `16..=256`).
    pub fn new(icon_target_px: u32) -> Self {
        Self {
            icon_target_px: icon_target_px.clamp(16, 256),
            explorer_remote: None,
            cached_reg_records: Vec::new(),
            last_reg_refresh_ms: 0,
            pid_exe_cache: HashMap::new(),
            slots: HashMap::new(),
            slot_order: Vec::new(),
            last_committed_entries: Vec::new(),
            pending_blinking_clears: Vec::new(),
        }
    }

    /// Creates a new incremental tray scanner sized for the primary monitor's DPI scale.
    pub fn with_default_dpi() -> Self {
        Self::new(query_default_tray_icon_size_px())
    }

    /// Immediately clears `is_blinking = false` for runtime slot `key` (e.g. user left/right click).
    /// Returns `true` if the slot was previously blinking.
    pub fn notify_slot_clicked(&mut self, key: TrayRuntimeKey) -> bool {
        let Some(slot) = self.slots.get_mut(&key) else {
            return false;
        };
        if slot.blink.clear_on_click() {
            if !self.pending_blinking_clears.contains(&key) {
                self.pending_blinking_clears.push(key);
            }
            true
        } else {
            false
        }
    }

    /// Alias for [`Self::notify_slot_clicked`].
    #[inline]
    pub fn clear_blinking(&mut self, key: TrayRuntimeKey) -> bool {
        self.notify_slot_clicked(key)
    }

    /// Immediately clears `is_blinking = false` for the tracked slot whose [`TrayIconEntry::id`]
    /// matches `id`. Returns `true` if a matching slot was previously blinking.
    pub fn notify_entry_id_clicked(&mut self, id: &str) -> bool {
        let key = self
            .slots
            .values()
            .find(|s| s.id == id)
            .map(|s| s.key);
        key.is_some_and(|k| self.notify_slot_clicked(k))
    }

    /// Returns the current in-place tray entries without performing a new poll.
    pub fn current_entries(&self) -> Vec<TrayIconEntry> {
        self.slot_order
            .iter()
            .filter_map(|k| self.slots.get(k).map(TraySlotState::to_entry))
            .collect()
    }

    /// Returns `true` when at least one tracked slot is currently blinking or in `1200 ms` ghost hold.
    pub fn has_active_animation_or_hold(&self) -> bool {
        self.slots
            .values()
            .any(|s| s.blink.is_blinking || s.ghost_hold_since_ms.is_some())
    }

    /// Executes a live incremental poll across all three `ToolbarWindow32` containers at `now_ms`.
    pub fn poll_live(&mut self, now_ms: u64) -> TrayPollResult {
        let toolbars = find_tray_toolbars_detailed();
        if toolbars.is_empty() {
            self.explorer_remote = None;
            return self.poll_with_snapshot_and_liveness(
                now_ms,
                &[],
                |_| TrayIconFrame::InvalidOrMissing,
                |_| None,
                |hwnd| hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as usize as *mut c_void))) }.as_bool(),
            );
        }

        // Refresh registry metadata lazily (~every 3 s or on first poll) so steady-state `120 ms`
        // ticks perform zero registry I/O.
        if self.last_reg_refresh_ms == 0
            || now_ms.saturating_sub(self.last_reg_refresh_ms) >= 3_000
        {
            self.cached_reg_records = read_notify_icon_reg_metadata();
            self.last_reg_refresh_ms = now_ms;
            if self.pid_exe_cache.len() > 256 {
                self.pid_exe_cache.clear();
            }
        }

        let explorer_pid = shell_owner_pid();
        let show_all = is_windows_show_all_tray_icons_enabled();
        let mut samples: Vec<RawToolbarSlotSample> = Vec::new();
        for tb in &toolbars {
            read_toolbar_slot_samples_cached(
                tb.hwnd,
                tb.container,
                explorer_pid,
                &self.cached_reg_records,
                show_all,
                &mut self.explorer_remote,
                &mut self.pid_exe_cache,
                &mut samples,
            );
        }

        let target_px = self.icon_target_px;
        self.poll_with_snapshot_and_liveness(
            now_ms,
            &samples,
            |sample| {
                decode_tray_hicon_frame(
                    if sample.raw_hicon != 0 {
                        HICON(sample.raw_hicon as usize as *mut c_void)
                    } else {
                        HICON::default()
                    },
                    target_px,
                )
            },
            |sample| {
                let real_exe = (!sample.exe_path.is_empty() && !is_class_identity(&sample.exe_path))
                    .then(|| PathBuf::from(&sample.exe_path));
                extract_tray_stage_c_fallback_icon(
                    sample.owner_hwnd,
                    real_exe.as_deref(),
                    target_px,
                )
            },
            |hwnd| hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as usize as *mut c_void))) }.as_bool(),
        )
    }

    /// Pure deterministic incremental poll over pre-collected toolbar slot samples with injectable
    /// `now_ms`, `decode_hicon`, and `decode_stage_c` closures (zero Win32 / live Explorer dependency).
    ///
    /// Absent previously visible slots are assumed to have a live owner HWND (entering `1200 ms`
    /// ghost hold); pass an explicit `is_hwnd_alive` predicate via
    /// [`Self::poll_with_snapshot_and_liveness`] to also exercise immediate `!IsWindow` zombie pruning.
    pub fn poll_with_snapshot<D, F>(
        &mut self,
        now_ms: u64,
        samples: &[RawToolbarSlotSample],
        decode_hicon: D,
        decode_stage_c: F,
    ) -> TrayPollResult
    where
        D: FnMut(&RawToolbarSlotSample) -> TrayIconFrame,
        F: FnMut(&RawToolbarSlotSample) -> Option<IconRgba>,
    {
        self.poll_with_snapshot_and_liveness(now_ms, samples, decode_hicon, decode_stage_c, |_| true)
    }

    /// Full deterministic incremental poll with injectable `is_hwnd_alive(owner_hwnd) -> bool`.
    pub fn poll_with_snapshot_and_liveness<D, F, L>(
        &mut self,
        now_ms: u64,
        samples: &[RawToolbarSlotSample],
        mut decode_hicon: D,
        mut decode_stage_c: F,
        mut is_hwnd_alive: L,
    ) -> TrayPollResult
    where
        D: FnMut(&RawToolbarSlotSample) -> TrayIconFrame,
        F: FnMut(&RawToolbarSlotSample) -> Option<IconRgba>,
        L: FnMut(isize) -> bool,
    {
        // Step 1: Deduplicate samples across the 3 ToolbarWindow32 containers strictly by
        // `(owner_hwnd, uid)`, preferring non-NIS_HIDDEN & non-zero `raw_hicon` records.
        let mut merged_by_key: HashMap<TrayRuntimeKey, RawToolbarSlotSample> = HashMap::new();
        let mut merged_order: Vec<TrayRuntimeKey> = Vec::new();
        let mut dead_keys: HashSet<TrayRuntimeKey> = HashSet::new();

        for s in samples {
            if s.owner_hwnd == 0 {
                continue;
            }
            let key = (s.owner_hwnd, s.uid);
            if !s.hwnd_valid {
                dead_keys.insert(key);
                continue;
            }
            dead_keys.remove(&key);
            if let Some(dst) = merged_by_key.get_mut(&key) {
                let dst_nis_hidden = (dst.dw_state & NIS_HIDDEN_FLAG) != 0;
                let src_nis_hidden = (s.dw_state & NIS_HIDDEN_FLAG) != 0;
                let dst_tb_hidden = (dst.fs_state & TBSTATE_HIDDEN_FLAG) != 0;
                let src_tb_hidden = (s.fs_state & TBSTATE_HIDDEN_FLAG) != 0;
                let preferred = (dst_nis_hidden && !src_nis_hidden)
                    || (dst_nis_hidden == src_nis_hidden
                        && ((dst.raw_hicon == 0 && s.raw_hicon != 0)
                            || (dst_tb_hidden && !src_tb_hidden)));

                if s.container.priority() > dst.container.priority() {
                    dst.container = s.container;
                }
                dst.is_promoted = dst.is_promoted || s.is_promoted;
                if preferred {
                    dst.raw_hicon = s.raw_hicon;
                    dst.i_bitmap = s.i_bitmap;
                    dst.fs_state = s.fs_state;
                    dst.dw_state = s.dw_state;
                } else {
                    if dst.raw_hicon == 0 && s.raw_hicon != 0 {
                        dst.raw_hicon = s.raw_hicon;
                    }
                    if dst.i_bitmap == 0 && s.i_bitmap != 0 {
                        dst.i_bitmap = s.i_bitmap;
                    }
                }
                if (preferred || dst.callback_message == 0) && s.callback_message != 0 {
                    dst.callback_message = s.callback_message;
                }
                if (preferred || dst.version == 0) && s.version != 0 {
                    dst.version = s.version;
                }
                if (preferred && !s.tooltip.is_empty()) || dst.tooltip.is_empty() {
                    dst.tooltip = s.tooltip.clone();
                }
                if (preferred && !s.exe_path.is_empty()) || dst.exe_path.is_empty() {
                    dst.exe_path = s.exe_path.clone();
                }
                if dst.guid.is_none() && s.guid.is_some() {
                    dst.guid = s.guid.clone();
                }
            } else {
                merged_order.push(key);
                merged_by_key.insert(key, s.clone());
            }
        }

        let mut changed_revisions: Vec<(TrayRuntimeKey, u64)> = Vec::new();
        let mut blinking_changes: Vec<(TrayRuntimeKey, bool)> = Vec::new();
        let mut removed_slots: Vec<TrayRuntimeKey> = Vec::new();
        let mut expired_keys: Vec<TrayRuntimeKey> = Vec::new();
        let mut gdi_decode_count: usize = 0;
        let mut stage_c_fallback_count: usize = 0;
        let mut metadata_or_membership_changed = false;

        // Flush any click-triggered blink clears recorded since the last poll.
        for key in std::mem::take(&mut self.pending_blinking_clears) {
            if self.slots.contains_key(&key) {
                blinking_changes.push((key, false));
            }
        }

        let mut present_keys: HashSet<TrayRuntimeKey> = HashSet::with_capacity(merged_order.len());

        // Step 2: Process every live/present button sample.
        for key in &merged_order {
            let sample = &merged_by_key[key];
            present_keys.insert(*key);
            let is_nis_hidden = (sample.dw_state & NIS_HIDDEN_FLAG) != 0;
            let is_empty_placeholder =
                sample.raw_hicon == 0 && (sample.fs_state & TBSTATE_HIDDEN_FLAG) != 0;

            if let Some(slot) = self.slots.get_mut(key) {
                // Keep metadata fresh without wiping non-empty fields on sparse samples.
                let recovering_from_absence = slot.absent_in_prev_poll;
                slot.absent_in_prev_poll = false;
                if sample.container != slot.container {
                    slot.container = sample.container;
                }
                if sample.callback_message != 0 && sample.callback_message != slot.callback_message {
                    slot.callback_message = sample.callback_message;
                    metadata_or_membership_changed = true;
                }
                if sample.version != 0 && sample.version != slot.version {
                    slot.version = sample.version;
                    metadata_or_membership_changed = true;
                }
                // Explorer may rebuild its toolbar (e.g. after `explorer.exe` restarts or an
                // icon migrates between Pinned / Overflow): keep the relay anchor fresh so the
                // UIPI `ToolbarWindow32` bridge never targets a stale command id.
                if sample.source_toolbar_hwnd != 0
                    && (sample.source_toolbar_hwnd != slot.source_toolbar_hwnd
                        || sample.toolbar_command_id != slot.toolbar_command_id)
                {
                    slot.source_toolbar_hwnd = sample.source_toolbar_hwnd;
                    slot.toolbar_command_id = sample.toolbar_command_id;
                    metadata_or_membership_changed = true;
                }
                if !sample.tooltip.is_empty() && sample.tooltip != slot.tooltip {
                    slot.tooltip = sample.tooltip.clone();
                    metadata_or_membership_changed = true;
                }
                if !sample.exe_path.is_empty() && sample.exe_path != slot.exe_path {
                    slot.exe_path = sample.exe_path.clone();
                    metadata_or_membership_changed = true;
                }
                if slot.guid.is_none()
                    && let Some(ref g) = sample.guid
                {
                    slot.guid = Some(g.clone());
                    slot.id = make_tray_id(sample.owner_hwnd, sample.uid, slot.guid.as_deref());
                    metadata_or_membership_changed = true;
                }
                if sample.is_promoted != slot.is_promoted {
                    slot.is_promoted = sample.is_promoted;
                    metadata_or_membership_changed = true;
                }

                if is_nis_hidden || is_empty_placeholder {
                    slot.last_raw_hicon = sample.raw_hicon;
                    slot.last_i_bitmap = sample.i_bitmap;
                    slot.last_dw_state = sample.dw_state;
                    if !slot.has_ever_had_visible_icon {
                        expired_keys.push(*key);
                    } else {
                        let since = *slot.ghost_hold_since_ms.get_or_insert(now_ms);
                        if now_ms.saturating_sub(since) > TRAY_GHOST_HOLD_MS {
                            expired_keys.push(*key);
                        } else {
                            slot.apply_frame_transition(
                                None,
                                true,
                                BLANK_FRAME_HASH,
                                now_ms,
                                &mut changed_revisions,
                                &mut blinking_changes,
                            );
                        }
                    }
                    continue;
                }

                let tuple_changed = sample.raw_hicon != slot.last_raw_hicon
                    || sample.i_bitmap != slot.last_i_bitmap
                    || sample.dw_state != slot.last_dw_state;
                let blink_recheck_due = slot.blink.is_blinking
                    && sample.raw_hicon != 0
                    && now_ms.saturating_sub(slot.last_decoded_at_ms) >= TRAY_BLINK_RECHECK_MS;
                let needs_decode = tuple_changed || recovering_from_absence || blink_recheck_due;

                if needs_decode {
                    slot.last_raw_hicon = sample.raw_hicon;
                    slot.last_i_bitmap = sample.i_bitmap;
                    slot.last_dw_state = sample.dw_state;
                    slot.last_decoded_at_ms = now_ms;

                    let decoded = if sample.raw_hicon == 0 {
                        TrayIconFrame::InvalidOrMissing
                    } else {
                        gdi_decode_count += 1;
                        decode_hicon(sample)
                    };

                    match decoded {
                        TrayIconFrame::Visible(icon) => {
                            let hash = compute_tray_frame_hash(Some(&icon));
                            if hash == BLANK_FRAME_HASH {
                                // Defensive guard: all-transparent pixels must behave as IntentionalBlank.
                                slot.ghost_hold_since_ms = None;
                                slot.apply_frame_transition(
                                    None,
                                    true,
                                    BLANK_FRAME_HASH,
                                    now_ms,
                                    &mut changed_revisions,
                                    &mut blinking_changes,
                                );
                            } else {
                                slot.has_ever_had_visible_icon = true;
                                slot.ghost_hold_since_ms = None;
                                slot.apply_frame_transition(
                                    Some(icon),
                                    false,
                                    hash,
                                    now_ms,
                                    &mut changed_revisions,
                                    &mut blinking_changes,
                                );
                            }
                        }
                        TrayIconFrame::IntentionalBlank => {
                            // STRICTLY FORBIDDEN to call Stage C fallback on intentional blank frames.
                            slot.ghost_hold_since_ms = None;
                            slot.apply_frame_transition(
                                None,
                                true,
                                BLANK_FRAME_HASH,
                                now_ms,
                                &mut changed_revisions,
                                &mut blinking_changes,
                            );
                        }
                        TrayIconFrame::InvalidOrMissing => {
                            if !slot.has_ever_had_visible_icon {
                                stage_c_fallback_count += 1;
                                let fb = decode_stage_c(sample)
                                    .filter(tray_icon_has_visible_pixels);
                                let hash = compute_tray_frame_hash(fb.as_ref());
                                slot.ghost_hold_since_ms = None;
                                slot.apply_frame_transition(
                                    fb,
                                    false,
                                    hash,
                                    now_ms,
                                    &mut changed_revisions,
                                    &mut blinking_changes,
                                );
                            } else {
                                // Previously visible slot now missing/invalid -> 1200 ms Ghost Hold.
                                let since = *slot.ghost_hold_since_ms.get_or_insert(now_ms);
                                if now_ms.saturating_sub(since) > TRAY_GHOST_HOLD_MS {
                                    expired_keys.push(*key);
                                } else {
                                    slot.apply_frame_transition(
                                        None,
                                        true,
                                        BLANK_FRAME_HASH,
                                        now_ms,
                                        &mut changed_revisions,
                                        &mut blinking_changes,
                                    );
                                }
                            }
                        }
                    }
                } else if let Some(since) = slot.ghost_hold_since_ms
                    && now_ms.saturating_sub(since) > TRAY_GHOST_HOLD_MS
                {
                    expired_keys.push(*key);
                }
            } else {
                // Brand-new slot.
                if is_nis_hidden || is_empty_placeholder {
                    continue;
                }
                let decoded = if sample.raw_hicon == 0 {
                    TrayIconFrame::InvalidOrMissing
                } else {
                    gdi_decode_count += 1;
                    decode_hicon(sample)
                };
                let (current_icon, is_blank_frame, last_frame_hash, has_ever_had_visible_icon) =
                    match decoded {
                        TrayIconFrame::Visible(icon) => {
                            let hash = compute_tray_frame_hash(Some(&icon));
                            if hash == BLANK_FRAME_HASH {
                                (None, true, BLANK_FRAME_HASH, false)
                            } else {
                                (Some(icon), false, hash, true)
                            }
                        }
                        TrayIconFrame::IntentionalBlank => {
                            // STRICTLY FORBIDDEN to trigger Stage C fallback on IntentionalBlank.
                            (None, true, BLANK_FRAME_HASH, false)
                        }
                        TrayIconFrame::InvalidOrMissing => {
                            stage_c_fallback_count += 1;
                            let fb = decode_stage_c(sample).filter(tray_icon_has_visible_pixels);
                            let hash = compute_tray_frame_hash(fb.as_ref());
                            (fb, false, hash, false)
                        }
                    };
                let norm_guid = normalized_guid_string(sample.guid.as_deref());
                let id = make_tray_id(sample.owner_hwnd, sample.uid, norm_guid.as_deref());
                let state = TraySlotState {
                    key: *key,
                    id,
                    container: sample.container,
                    callback_message: sample.callback_message,
                    version: sample.version,
                    tooltip: sample.tooltip.clone(),
                    exe_path: sample.exe_path.clone(),
                    guid: norm_guid,
                    is_promoted: sample.is_promoted,
                    last_raw_hicon: sample.raw_hicon,
                    last_i_bitmap: sample.i_bitmap,
                    last_dw_state: sample.dw_state,
                    has_ever_had_visible_icon,
                    ghost_hold_since_ms: None,
                    absent_in_prev_poll: false,
                    current_icon,
                    is_blank_frame,
                    last_frame_hash,
                    frame_revision: 1,
                    last_decoded_at_ms: now_ms,
                    blink: TrayBlinkTracker::default(),
                    source_toolbar_hwnd: sample.source_toolbar_hwnd,
                    toolbar_command_id: sample.toolbar_command_id,
                };
                self.slots.insert(*key, state);
                self.slot_order.push(*key);
                changed_revisions.push((*key, 1));
                metadata_or_membership_changed = true;
            }
        }

        // Step 3: Handle slots absent from this snapshot (dead `!IsWindow` => immediate prune;
        // live owner HWND with `has_ever_had_visible_icon` => 1200 ms In-Place Ghost Hold).
        let existing_order = self.slot_order.clone();
        for key in existing_order {
            if present_keys.contains(&key) {
                continue;
            }
            if dead_keys.contains(&key) || !is_hwnd_alive(key.0) {
                expired_keys.push(key);
                continue;
            }
            if let Some(slot) = self.slots.get_mut(&key) {
                if !slot.has_ever_had_visible_icon {
                    expired_keys.push(key);
                } else {
                    slot.absent_in_prev_poll = true;
                    let since = *slot.ghost_hold_since_ms.get_or_insert(now_ms);
                    if now_ms.saturating_sub(since) > TRAY_GHOST_HOLD_MS {
                        expired_keys.push(key);
                    } else {
                        slot.apply_frame_transition(
                            None,
                            true,
                            BLANK_FRAME_HASH,
                            now_ms,
                            &mut changed_revisions,
                            &mut blinking_changes,
                        );
                    }
                }
            }
        }

        // Step 4: Permanently remove expired ghost-hold / dead-HWND slots.
        if !expired_keys.is_empty() {
            let expired_set: HashSet<TrayRuntimeKey> = expired_keys.into_iter().collect();
            self.slot_order.retain(|k| !expired_set.contains(k));
            for key in expired_set {
                if self.slots.remove(&key).is_some() {
                    removed_slots.push(key);
                    metadata_or_membership_changed = true;
                }
            }
        }

        // Step 5: Advance `2.2 s` (`2200 ms`) blink idle auto-clear across all surviving slots.
        for key in &self.slot_order {
            if let Some(slot) = self.slots.get_mut(key)
                && let Some(flipped) = slot.blink.sweep_idle(now_ms)
            {
                blinking_changes.push((*key, flipped));
            }
        }

        // Step 6: Build ordered entries & determine dirty wakeup flag (`0 fps` when idle).
        let entries: Vec<TrayIconEntry> = self
            .slot_order
            .iter()
            .filter_map(|k| self.slots.get(k).map(TraySlotState::to_entry))
            .collect();
        let has_visual_change = !changed_revisions.is_empty()
            || !blinking_changes.is_empty()
            || !removed_slots.is_empty()
            || metadata_or_membership_changed
            || entries != self.last_committed_entries;
        if has_visual_change {
            self.last_committed_entries = entries.clone();
        }

        TrayPollResult {
            entries,
            has_visual_change,
            changed_revisions,
            blinking_changes,
            removed_slots,
            gdi_decode_count,
            stage_c_fallback_count,
        }
    }
}

/// Lightweight zero-GDI toolbar memory reader backing [`TrayScanner::poll_live`].
///
/// Persists and reuses `explorer_remote` (`CachedExplorerRemote`), reopening automatically if
/// `explorer_pid` changes or `ReadProcessMemory` fails. Never calls `GetIconInfo` / `DrawIconEx`.
#[allow(clippy::too_many_arguments)]
fn read_toolbar_slot_samples_cached(
    tb_hwnd: HWND,
    container: TrayToolbarContainer,
    explorer_pid: Option<u32>,
    reg_records: &[NotifyIconRegRecord],
    show_all: bool,
    explorer_remote: &mut Option<CachedExplorerRemote>,
    pid_exe_cache: &mut HashMap<u32, String>,
    out: &mut Vec<RawToolbarSlotSample>,
) {
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(tb_hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return;
    }

    let mut raw_count: usize = 0;
    let count_ok = unsafe {
        SendMessageTimeoutW(
            tb_hwnd,
            TB_BUTTONCOUNT,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            40,
            Some(&mut raw_count),
        )
    };
    if count_ok.0 == 0 || raw_count == 0 {
        return;
    }
    let count = raw_count.min(MAX_TOOLBAR_BUTTONS);

    for attempt in 0..2 {
        let was_reused = explorer_remote.as_ref().is_some_and(|c| c.pid == pid);
        let Some((process_ref, remote_ptr)) =
            CachedExplorerRemote::acquire_for_pid(explorer_remote, pid)
        else {
            return;
        };
        let process_h = *process_ref;

        let mut is_wow64 = BOOL(0);
        let use_32bit =
            unsafe { IsWow64Process(process_h, &mut is_wow64) }.is_ok() && is_wow64.as_bool();

        let start_len = out.len();
        let mut rpm_failed = false;

        for idx in 0..count {
            let mut res: usize = 0;
            let ok = unsafe {
                SendMessageTimeoutW(
                    tb_hwnd,
                    TB_GETBUTTON,
                    WPARAM(idx),
                    LPARAM(remote_ptr as isize),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    40,
                    Some(&mut res),
                )
            };
            if ok.0 == 0 || res == 0 {
                continue;
            }

            let (i_bitmap, fs_state, dw_data_addr, i_string, id_command): (i32, u8, usize, isize, i32) =
                if use_32bit {
                    let mut btn32 = TbButton32::default();
                    let mut read_bytes: usize = 0;
                    let read_btn = unsafe {
                        ReadProcessMemory(
                            process_h,
                            remote_ptr,
                            &mut btn32 as *mut TbButton32 as *mut c_void,
                            size_of::<TbButton32>(),
                            Some(&mut read_bytes),
                        )
                    };
                    if read_btn.is_err()
                        || read_bytes < size_of::<TbButton32>()
                        || btn32.dw_data == 0
                    {
                        if read_btn.is_err() {
                            rpm_failed = true;
                        }
                        continue;
                    }
                    (
                        btn32.i_bitmap,
                        btn32.fs_state,
                        btn32.dw_data as usize,
                        btn32.i_string as isize,
                        btn32.id_command,
                    )
                } else {
                    let mut btn = TBBUTTON::default();
                    let mut read_bytes: usize = 0;
                    let read_btn = unsafe {
                        ReadProcessMemory(
                            process_h,
                            remote_ptr,
                            &mut btn as *mut TBBUTTON as *mut c_void,
                            size_of::<TBBUTTON>(),
                            Some(&mut read_bytes),
                        )
                    };
                    if read_btn.is_err() || read_bytes < size_of::<TBBUTTON>() || btn.dwData == 0 {
                        if read_btn.is_err() {
                            rpm_failed = true;
                        }
                        continue;
                    }
                    (
                        btn.iBitmap,
                        btn.fsState,
                        btn.dwData,
                        btn.iString,
                        btn.idCommand,
                    )
                };

            let (raw_owner_hwnd, u_id, u_callback_message, dw_state, u_version, raw_hicon): (
                u64,
                u32,
                u32,
                u32,
                u32,
                u64,
            ) = if use_32bit {
                let mut data32 = TrayData32::default();
                let mut data_read: usize = 0;
                let read_data = unsafe {
                    ReadProcessMemory(
                        process_h,
                        dw_data_addr as *const c_void,
                        &mut data32 as *mut TrayData32 as *mut c_void,
                        size_of::<TrayData32>(),
                        Some(&mut data_read),
                    )
                };
                if read_data.is_err() || data_read < size_of::<TrayData32>() || data32.hwnd == 0 {
                    if read_data.is_err() {
                        rpm_failed = true;
                    }
                    continue;
                }
                (
                    data32.hwnd as u64,
                    data32.u_id,
                    data32.u_callback_message,
                    data32.dw_state,
                    data32.u_version,
                    data32.h_icon as u64,
                )
            } else {
                let mut data = TrayData64::default();
                let mut data_read: usize = 0;
                let read_data = unsafe {
                    ReadProcessMemory(
                        process_h,
                        dw_data_addr as *const c_void,
                        &mut data as *mut TrayData64 as *mut c_void,
                        size_of::<TrayData64>(),
                        Some(&mut data_read),
                    )
                };
                if read_data.is_err() || data_read < size_of::<TrayData64>() || data.hwnd == 0 {
                    if read_data.is_err() {
                        rpm_failed = true;
                    }
                    continue;
                }
                (
                    data.hwnd,
                    data.u_id,
                    data.u_callback_message,
                    data.dw_state,
                    data.u_version,
                    data.h_icon,
                )
            };

            let target_hwnd = normalize_tray_owner_hwnd(raw_owner_hwnd);
            if target_hwnd == 0 {
                continue;
            }
            let target_h = HWND(target_hwnd as usize as *mut c_void);
            let h_icon_raw = raw_hicon as isize;
            let hwnd_valid = unsafe { IsWindow(Some(target_h)) }.as_bool();

            let mut owner_pid: u32 = 0;
            if hwnd_valid {
                unsafe {
                    let _ = GetWindowThreadProcessId(target_h, Some(&mut owner_pid));
                }
            }
            let (exe_path, _identity_kind, class_name) = if hwnd_valid {
                resolve_tray_owner_identity(owner_pid, target_h, pid_exe_cache)
            } else {
                (String::new(), TrayIdentityKind::None, String::new())
            };
            let exe_file_lower = Path::new(&exe_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();

            let tooltip = if i_string > 0 {
                sanitize_tray_tooltip(&read_remote_utf16(process_h, i_string as usize, 256))
            } else {
                String::new()
            };

            let is_explorer_owner = owner_pid != 0
                && (Some(owner_pid) == explorer_pid || exe_file_lower == "explorer.exe");
            let reg_hit = if !reg_records.is_empty() {
                find_matching_reg_record(reg_records, None, &exe_path, u_id)
            } else {
                None
            };
            let reg_guid = reg_hit.and_then(|r| normalized_guid_string(r.icon_guid.as_deref()));
            let is_bluetooth = classify_explorer_allowlisted_guid(reg_guid.as_deref())
                .is_some_and(|k| k == ExplorerAllowlistedTrayGuid::Bluetooth)
                || is_bluetooth_hint(&tooltip, &class_name);
            let is_security_center =
                is_security_center_hint(&tooltip, &class_name, &exe_file_lower);

            // Preserve `NisHidden` / `EmptyPlaceholderSlot` / `DeadOwnerHwnd` for stateful
            // `TrayScanner` handling (1200 ms Ghost Hold vs immediate dead-HWND cleanup), while
            // filtering Explorer chrome and self shell windows right away.
            if let Some(reason) = classify_toolbar_tray_button(&TrayButtonFacts {
                hwnd_valid,
                owner_hwnd: target_hwnd,
                fs_state,
                dw_state,
                h_icon: h_icon_raw,
                is_explorer_owner,
                is_self_shell_app: exe_file_lower == "shell-app.exe",
                reg_guid: reg_guid.as_deref(),
                is_bluetooth,
                is_security_center,
            }) && !matches!(
                reason,
                TrayFilterReason::NisHidden
                    | TrayFilterReason::EmptyPlaceholderSlot
                    | TrayFilterReason::DeadOwnerHwnd
            ) {
                continue;
            }

            let is_promoted = show_all
                || default_is_promoted_for_source(Some(container), reg_hit.map(|r| r.is_promoted));

            out.push(RawToolbarSlotSample {
                container,
                source_toolbar_hwnd: tb_hwnd.0 as isize,
                toolbar_command_id: id_command.max(0) as u32,
                owner_hwnd: target_hwnd,
                uid: u_id,
                callback_message: u_callback_message,
                version: parse_traydata_version(dw_state, u_version),
                raw_hicon: h_icon_raw,
                i_bitmap,
                fs_state,
                dw_state,
                tooltip,
                exe_path,
                guid: reg_guid,
                hwnd_valid,
                is_promoted,
            });
        }

        if rpm_failed {
            *explorer_remote = None;
            if attempt == 0 && was_reused && out.len() == start_len {
                continue;
            }
        }
        break;
    }
}


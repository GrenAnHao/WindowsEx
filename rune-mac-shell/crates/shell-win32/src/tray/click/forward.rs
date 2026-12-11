//! Anchored tray click forwarding (`forward_tray_click*`), cross-IL UIPI relay, and post-click
//! escalation.

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, IsWindow, PostMessageW, WM_NULL,
};

use crate::window_tracker::ScreenRectPx;
use crate::{Result, ShellWin32Error};

use super::super::core::relay_tray_click_via_explorer_toolbar;
use super::super::popup_guard::{
    arm_tray_menu_menubar_align, cancel_active_tray_popup_guard, cancel_previous_tray_menu_owner,
    collect_tray_entry_tree_pids, enumerate_live_tray_popups_filtered, force_grant_tray_foreground,
    post_click_popup_stabilizer_burst, probe_unknown_tray_version_with_v4_packing,
    record_tray_menu_owner, restore_foreground_after_silent_tray_handoff,
    snapshot_tray_visible_hwnds_with_pids, stabilize_tray_popups_with_icon,
};
use super::super::types::{
    ExplorerAllowlistedTrayGuid, TrayClickKind, TrayClickOutcome, TrayIconEntry,
    open_explorer_allowlisted_fallback,
};
use super::super::uia::{should_fallback_explorer_bluetooth_after_post, try_invoke_tray_icon_uia};
use super::callbacks::{
    PROXY_NOTIFY_SEQ, is_pid_uipi_restricted, record_forwarded_tray_target,
    tray_owner_thread_in_menu_mode,
};
use super::protocol::{
    ensure_cursor_on_tray_icon, pack_tray_click_messages_with_anchor,
    sync_tray_click_anchor_rect, synthesize_click_anchor_rect, tray_icon_center_pt_phys,
};
use super::resolve::{
    PreparedClickTarget, collect_pre_click_baseline_visible, resolve_click_target_entry,
    supplement_live_owner_metadata,
};
use super::wake::{
    focus_existing_tray_window, has_observable_tray_click_reaction,
    relocate_bottom_uia_popups_to_menubar, wake_tray_application,
};

struct ClickDispatchCtx<'a> {
    effective: &'a TrayIconEntry,
    kind: TrayClickKind,
    cursor_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
    session_gen: u64,
    callback_verified: bool,
    version_verified: bool,
    authoritative_class: bool,
    explorer_allowlisted: Option<ExplorerAllowlistedTrayGuid>,
    expanded_pids: &'a [u32],
    initial_fg: HWND,
    pre_notify_seq: u64,
    baseline_visible: &'a HashSet<isize>,
}

struct StabilizerBurstArgs<'a> {
    session_gen: u64,
    effective: &'a TrayIconEntry,
    kind: TrayClickKind,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
    anchor_pt_phys: (i32, i32),
    tree_pids: &'a HashSet<u32>,
    baseline_visible: &'a HashSet<isize>,
}

fn invoke_uia_with_stabilizer(args: &StabilizerBurstArgs<'_>) -> bool {
    let any_popup = post_click_popup_stabilizer_burst(
        args.session_gen,
        args.effective.clone(),
        args.kind,
        args.menubar_rect_px,
        args.icon_rect_px,
        args.baseline_visible.clone(),
        true,
    );
    relocate_bottom_uia_popups_to_menubar(
        args.tree_pids,
        args.menubar_rect_px,
        args.icon_rect_px,
        args.anchor_pt_phys,
        true,
        args.baseline_visible,
    );
    any_popup
}

struct LiveCallbackPost<'a> {
    effective: &'a TrayIconEntry,
    hwnd: HWND,
    kind: TrayClickKind,
    cursor_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
    target_pid: u32,
    target_uipi: bool,
    callback_verified: bool,
    authoritative_class: bool,
    item_id: &'a str,
    item_exe: &'a str,
}

fn post_live_callback_messages(req: &LiveCallbackPost<'_>) -> (bool, bool, bool, bool) {
    let tree_pids = collect_tray_entry_tree_pids(req.effective);
    // Real cross-thread foreground handoff MUST precede every click message so the owner
    // thread owns a genuine foreground context when its TrackPopupMenuEx computes the
    // anchor (WS_EX_NOACTIVATE MenuBar -> bare SetForegroundWindow would be rejected).
    let fg_handoff_applied =
        force_grant_tray_foreground(req.hwnd, req.target_pid, &tree_pids);
    record_forwarded_tray_target(req.effective.hwnd, req.item_id);

    crate::logger::log_info(format!(
        "tray click id={} kind={:?} hwnd=0x{:x} uid={} cb=0x{:x} ver={} verified={} auth={} exe='{}' pt=({}, {}) anchor=({}, {})",
        req.item_id,
        req.kind,
        req.effective.hwnd,
        req.effective.uid,
        req.effective.callback_message,
        req.effective.version,
        req.callback_verified,
        req.authoritative_class,
        req.item_exe,
        req.cursor_pt_phys.0,
        req.cursor_pt_phys.1,
        req.anchor_pt_phys.0,
        req.anchor_pt_phys.1,
    ));

    let messages = pack_tray_click_messages_with_anchor(
        req.effective,
        req.kind,
        req.cursor_pt_phys,
        req.anchor_pt_phys,
    );
    let mut all_ok = true;
    let mut access_denied = false;
    let mut uipi_denied = false;
    for msg in messages {
        if let Err(err) = unsafe {
            PostMessageW(
                Some(req.hwnd),
                msg.message,
                WPARAM(msg.wparam),
                LPARAM(msg.lparam),
            )
        } {
            all_ok = false;
            if err.code() == ERROR_ACCESS_DENIED.into() || req.target_uipi {
                uipi_denied = true;
            }
            access_denied = err.code() == ERROR_ACCESS_DENIED.into();
            crate::logger::log_warn(format!(
                "tray PostMessageW failed id={} hwnd=0x{:x} err={} uipi_denied={}",
                req.item_id, req.effective.hwnd, err, uipi_denied
            ));
            break;
        }
    }
    let mut posted_cleanly = false;
    let mut relayed_via_explorer = false;
    if all_ok {
        // Per MSDN Q135788, post `WM_NULL` to force a task switch so `TrackPopupMenu`
        // dismisses cleanly when the user subsequently clicks outside the menu.
        unsafe {
            let _ = PostMessageW(Some(req.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        }
        posted_cleanly = true;
    } else if access_denied {
        // UIPI: the owner is elevated (High IL) and blocks cross-IL `PostMessageW`.
        // Try explorer.exe's Medium-IL `ToolbarWindow32` relay first; on Win11 XAML-only
        // trays (`Ok(false)`), fall through below to Tier A UIAutomation invocation.
        match relay_tray_click_via_explorer_toolbar(req.effective, req.kind) {
            Ok(true) => relayed_via_explorer = true,
            Ok(false) => crate::logger::log_warn(format!(
                "tray UIPI blocked PostMessageW id={} hwnd=0x{:x} (no ToolbarWindow32 button); falling back to Tier A UIA",
                req.item_id, req.effective.hwnd
            )),
            Err(err) => crate::logger::log_warn(format!(
                "tray UIPI relay failed id={} hwnd=0x{:x} err={err}; falling back to Tier A UIA",
                req.item_id, req.effective.hwnd
            )),
        }
    }
    (
        posted_cleanly,
        relayed_via_explorer,
        uipi_denied,
        fg_handoff_applied,
    )
}

fn check_click_reaction(ctx: &ClickDispatchCtx<'_>, owner_hwnd: HWND, tree_pids: &HashSet<u32>) -> bool {
    if ctx.explorer_allowlisted.is_some() {
        // For allowlisted `explorer.exe` icons (Bluetooth / Safely Remove
        // Hardware), require a genuinely new menu/popup/window rather than a
        // pre-existing foreground Desktop or File Explorer window.
        tray_owner_thread_in_menu_mode(ctx.effective.hwnd)
            || !enumerate_live_tray_popups_filtered(tree_pids, true, Some(ctx.baseline_visible))
                .is_empty()
            || snapshot_tray_visible_hwnds_with_pids(tree_pids) != *ctx.baseline_visible
    } else {
        has_observable_tray_click_reaction(
            owner_hwnd,
            ctx.initial_fg,
            tree_pids,
            ctx.baseline_visible,
            true,
        )
    }
}

fn collect_expanded_tree_pids(effective: &TrayIconEntry, pids: &[u32]) -> Vec<u32> {
    let mut set = collect_tray_entry_tree_pids(effective);
    for &p in pids {
        if p != 0 {
            set.insert(p);
        }
    }
    set.into_iter().collect()
}

fn arm_click_align(
    tree_pids: &HashSet<u32>,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
    anchor_pt_phys: (i32, i32),
    baseline_visible: &HashSet<isize>,
) {
    arm_tray_menu_menubar_align(
        tree_pids,
        menubar_rect_px,
        icon_rect_px,
        anchor_pt_phys,
        baseline_visible,
    );
}

fn try_double_click_escalation(
    ctx: &ClickDispatchCtx<'_>,
    owner_hwnd: HWND,
    tree_pids: &HashSet<u32>,
) -> bool {
    arm_click_align(
        tree_pids,
        ctx.menubar_rect_px,
        ctx.icon_rect_px,
        ctx.anchor_pt_phys,
        ctx.baseline_visible,
    );
    let dbl_msgs = pack_tray_click_messages_with_anchor(
        ctx.effective,
        TrayClickKind::DoubleClick,
        ctx.cursor_pt_phys,
        ctx.anchor_pt_phys,
    );
    for m in dbl_msgs {
        unsafe {
            let _ = PostMessageW(
                Some(owner_hwnd),
                m.message,
                WPARAM(m.wparam),
                LPARAM(m.lparam),
            );
        }
    }
    unsafe {
        let _ = PostMessageW(Some(owner_hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    }
    for step_ms in [25u64, 45] {
        thread::sleep(Duration::from_millis(step_ms));
        let _ = stabilize_tray_popups_with_icon(
            tree_pids,
            ctx.menubar_rect_px,
            ctx.icon_rect_px,
            true,
            true,
            Some(ctx.baseline_visible),
        );
        if PROXY_NOTIFY_SEQ.load(Ordering::Acquire) != ctx.pre_notify_seq
            || check_click_reaction(ctx, owner_hwnd, tree_pids)
        {
            return true;
        }
    }
    false
}

fn escalate_posted_left_click(
    ctx: &ClickDispatchCtx<'_>,
    any_popup_seen: bool,
    tree_pids: &HashSet<u32>,
    owner_hwnd: HWND,
) {
    let mut reacted = any_popup_seen
        || tray_owner_thread_in_menu_mode(ctx.effective.hwnd)
        || PROXY_NOTIFY_SEQ.load(Ordering::Acquire) != ctx.pre_notify_seq
        || check_click_reaction(ctx, owner_hwnd, tree_pids);
    // 1. `uVersion` UNKNOWN (`!version_verified && version == 0`, e.g. an elevated
    //    or non-re-registered Electron / Qt / .NET app): the legacy layout above was
    //    ignored, so replay once in v4 packing (still through the callback message) and
    //    remember the answer. Authoritatively-legacy owners are never probed.
    if !reacted && !ctx.version_verified && ctx.effective.version == 0 {
        arm_click_align(
            tree_pids,
            ctx.menubar_rect_px,
            ctx.icon_rect_px,
            ctx.anchor_pt_phys,
            ctx.baseline_visible,
        );
        let v4_reacted = probe_unknown_tray_version_with_v4_packing(
            ctx.effective,
            ctx.kind,
            ctx.cursor_pt_phys,
            ctx.anchor_pt_phys,
            tree_pids,
            ctx.menubar_rect_px,
            ctx.icon_rect_px,
            ctx.baseline_visible,
            ctx.session_gen,
            &|| {
                PROXY_NOTIFY_SEQ.load(Ordering::Acquire) != ctx.pre_notify_seq
                    || check_click_reaction(ctx, owner_hwnd, tree_pids)
            },
        );
        reacted = v4_reacted;
    }
    let known_v4_authoritative = ctx.authoritative_class
        && ctx.version_verified
        && ctx.effective.version == NOTIFYICON_VERSION_4;
    // 2. Classic Win32 tray utilities (`version == 0` or unverified) that ignore
    //    single `WM_LBUTTONUP` / `NIN_SELECT` and restore their hidden main window
    //    strictly on `WM_LBUTTONDBLCLK`.
    if !reacted
        && ((!ctx.callback_verified && !known_v4_authoritative) || ctx.effective.version == 0)
        && ctx.effective.callback_message != 0
        && unsafe { IsWindow(Some(owner_hwnd)) }.as_bool()
    {
        reacted = try_double_click_escalation(ctx, owner_hwnd, tree_pids);
    }
    // 3. Explorer XAML `NotifyIconView` UIA invocation (knows exact `uCallbackMessage`).
    if !reacted
        && !ctx.callback_verified
        && !known_v4_authoritative
        && try_invoke_tray_icon_uia(ctx.effective, TrayClickKind::LeftClick)
    {
        let _ = invoke_uia_with_stabilizer(&StabilizerBurstArgs {
            session_gen: ctx.session_gen,
            effective: ctx.effective,
            kind: ctx.kind,
            menubar_rect_px: ctx.menubar_rect_px,
            icon_rect_px: ctx.icon_rect_px,
            anchor_pt_phys: ctx.anchor_pt_phys,
            tree_pids,
            baseline_visible: ctx.baseline_visible,
        });
        reacted = check_click_reaction(ctx, owner_hwnd, tree_pids);
    }
    // 4. Focus/restore any live main window of the process family (never spawning exe),
    //    or for allowlisted `explorer.exe` Bluetooth icon open `ms-settings:bluetooth`
    //    (never focusing or launching a File Explorer folder window).
    if !reacted {
        if should_fallback_explorer_bluetooth_after_post(
            ctx.explorer_allowlisted,
            ctx.kind,
            reacted,
        ) {
            let _ = open_explorer_allowlisted_fallback(ExplorerAllowlistedTrayGuid::Bluetooth);
        } else if ctx.explorer_allowlisted.is_none() {
            let _ = focus_existing_tray_window(ctx.expanded_pids);
        }
    }
}

fn escalate_posted_right_click(
    ctx: &ClickDispatchCtx<'_>,
    any_popup_seen: bool,
    tree_pids: &HashSet<u32>,
) -> Option<TrayClickOutcome> {
    let mut popup_opened = any_popup_seen
        || tray_owner_thread_in_menu_mode(ctx.effective.hwnd)
        || !enumerate_live_tray_popups_filtered(tree_pids, true, Some(ctx.baseline_visible))
            .is_empty();
    // 1. `uVersion` UNKNOWN: legacy packing produced no menu — replay once in v4
    //    packing (`WM_RBUTTONDOWN -> WM_RBUTTONUP -> WM_CONTEXTMENU`, all through the
    //    callback message) and remember v4 for this owner if the menu appears.
    if !popup_opened && !ctx.version_verified && ctx.effective.version == 0 {
        arm_click_align(
            tree_pids,
            ctx.menubar_rect_px,
            ctx.icon_rect_px,
            ctx.anchor_pt_phys,
            ctx.baseline_visible,
        );
        popup_opened = probe_unknown_tray_version_with_v4_packing(
            ctx.effective,
            ctx.kind,
            ctx.cursor_pt_phys,
            ctx.anchor_pt_phys,
            tree_pids,
            ctx.menubar_rect_px,
            ctx.icon_rect_px,
            ctx.baseline_visible,
            ctx.session_gen,
            &|| false,
        );
    }
    // 2. Try Explorer XAML `NotifyIconView` UIA context-menu invocation.
    if !popup_opened && try_invoke_tray_icon_uia(ctx.effective, TrayClickKind::RightClick) {
        popup_opened = invoke_uia_with_stabilizer(&StabilizerBurstArgs {
            session_gen: ctx.session_gen,
            effective: ctx.effective,
            kind: ctx.kind,
            menubar_rect_px: ctx.menubar_rect_px,
            icon_rect_px: ctx.icon_rect_px,
            anchor_pt_phys: ctx.anchor_pt_phys,
            tree_pids,
            baseline_visible: ctx.baseline_visible,
        });
    }
    // 3. Still no native menu/popup: the app owns its menu lifetime — NEVER present a
    //    shell-drawn substitute menu. Report `NotFound` for diagnostics only.
    //    Deliberately do NOT hand the foreground back here: the click WAS delivered
    //    and self-drawn menus (Steam / Clash Verge / CEF) routinely need 100–300 ms to
    //    materialise; pulling the foreground out from under the owner at this point
    //    makes such a menu lose activation the moment it appears and vanish instantly.
    if !popup_opened {
        return Some(TrayClickOutcome::NotFound);
    }
    None
}

fn escalate_posted_double_click(
    ctx: &ClickDispatchCtx<'_>,
    any_popup_seen: bool,
    tree_pids: &HashSet<u32>,
    owner_hwnd: HWND,
) {
    if ctx.explorer_allowlisted != Some(ExplorerAllowlistedTrayGuid::Bluetooth) {
        return;
    }
    let mut reacted = any_popup_seen
        || tray_owner_thread_in_menu_mode(ctx.effective.hwnd)
        || PROXY_NOTIFY_SEQ.load(Ordering::Acquire) != ctx.pre_notify_seq
        || check_click_reaction(ctx, owner_hwnd, tree_pids);
    if !reacted
        && !ctx.callback_verified
        && try_invoke_tray_icon_uia(ctx.effective, TrayClickKind::LeftClick)
    {
        let _ = invoke_uia_with_stabilizer(&StabilizerBurstArgs {
            session_gen: ctx.session_gen,
            effective: ctx.effective,
            kind: TrayClickKind::LeftClick,
            menubar_rect_px: ctx.menubar_rect_px,
            icon_rect_px: ctx.icon_rect_px,
            anchor_pt_phys: ctx.anchor_pt_phys,
            tree_pids,
            baseline_visible: ctx.baseline_visible,
        });
        reacted = check_click_reaction(ctx, owner_hwnd, tree_pids);
    }
    if should_fallback_explorer_bluetooth_after_post(ctx.explorer_allowlisted, ctx.kind, reacted) {
        let _ = open_explorer_allowlisted_fallback(ExplorerAllowlistedTrayGuid::Bluetooth);
    }
}

fn handle_posted_click_escalation(ctx: &ClickDispatchCtx<'_>, target_pid: u32) -> TrayClickOutcome {
    // Distinguish `callback_verified` (from `NIM_ADD` / `NIM_MODIFY`, which do NOT carry
    // `uVersion`) from `version_verified` (from `NIM_SETVERSION` or `ToolbarWindow32`), and
    // also check reaction on cross-process `version == 0` callbacks so already-running `v4`
    // apps (`HIWORD(lParam) == uid`) and double-click-only `v0` apps escalate reliably!
    let cross_process = target_pid != 0 && target_pid != unsafe { GetCurrentProcessId() };
    let should_escalate = !ctx.callback_verified
        || (cross_process && (!ctx.version_verified || ctx.effective.version == 0));
    let any_popup_seen = if ctx.menubar_rect_px.is_some()
        || matches!(ctx.kind, TrayClickKind::LeftClick | TrayClickKind::RightClick)
        || ctx.explorer_allowlisted == Some(ExplorerAllowlistedTrayGuid::Bluetooth)
    {
        post_click_popup_stabilizer_burst(
            ctx.session_gen,
            ctx.effective.clone(),
            ctx.kind,
            ctx.menubar_rect_px,
            ctx.icon_rect_px,
            ctx.baseline_visible.clone(),
            should_escalate,
        )
    } else {
        false
    };
    if should_escalate {
        let tree_pids: HashSet<u32> = ctx.expanded_pids.iter().copied().collect();
        let owner_hwnd = HWND(ctx.effective.hwnd as *mut c_void);
        match ctx.kind {
            TrayClickKind::LeftClick => {
                escalate_posted_left_click(ctx, any_popup_seen, &tree_pids, owner_hwnd)
            }
            TrayClickKind::RightClick => {
                if let Some(outcome) = escalate_posted_right_click(ctx, any_popup_seen, &tree_pids)
                {
                    return outcome;
                }
            }
            TrayClickKind::DoubleClick => {
                escalate_posted_double_click(ctx, any_popup_seen, &tree_pids, owner_hwnd)
            }
        }
    }
    TrayClickOutcome::Delivered
}

fn fallback_unposted_click(
    ctx: &ClickDispatchCtx<'_>,
    resolved_exe: &Path,
    uipi_denied: bool,
    fg_handoff_applied: bool,
) -> Result<TrayClickOutcome> {
    let tree_pids_set: HashSet<u32> = ctx.expanded_pids.iter().copied().collect();
    let silent_handoff_owner = HWND(ctx.effective.hwnd as *mut c_void);
    let silent_exit = |outcome: TrayClickOutcome| {
        if fg_handoff_applied {
            restore_foreground_after_silent_tray_handoff(silent_handoff_owner, ctx.initial_fg);
        }
        outcome
    };
    match ctx.kind {
        TrayClickKind::RightClick => {
            if try_invoke_tray_icon_uia(ctx.effective, TrayClickKind::RightClick) {
                let opened = invoke_uia_with_stabilizer(&StabilizerBurstArgs {
                    session_gen: ctx.session_gen,
                    effective: ctx.effective,
                    kind: ctx.kind,
                    menubar_rect_px: ctx.menubar_rect_px,
                    icon_rect_px: ctx.icon_rect_px,
                    anchor_pt_phys: ctx.anchor_pt_phys,
                    tree_pids: &tree_pids_set,
                    baseline_visible: ctx.baseline_visible,
                });
                if opened
                    || !enumerate_live_tray_popups_filtered(
                        &tree_pids_set,
                        true,
                        Some(ctx.baseline_visible),
                    )
                    .is_empty()
                {
                    return Ok(TrayClickOutcome::Delivered);
                }
            }
            if uipi_denied || ctx.expanded_pids.iter().any(|&p| is_pid_uipi_restricted(p)) {
                Ok(silent_exit(TrayClickOutcome::UipiBlocked))
            } else {
                Ok(silent_exit(TrayClickOutcome::NotFound))
            }
        }
        TrayClickKind::LeftClick => {
            if try_invoke_tray_icon_uia(ctx.effective, TrayClickKind::LeftClick) {
                if ctx.menubar_rect_px.is_some() {
                    let _ = invoke_uia_with_stabilizer(&StabilizerBurstArgs {
                        session_gen: ctx.session_gen,
                        effective: ctx.effective,
                        kind: ctx.kind,
                        menubar_rect_px: ctx.menubar_rect_px,
                        icon_rect_px: ctx.icon_rect_px,
                        anchor_pt_phys: ctx.anchor_pt_phys,
                        tree_pids: &tree_pids_set,
                        baseline_visible: ctx.baseline_visible,
                    });
                }
                return Ok(TrayClickOutcome::Delivered);
            }
            if let Some(allowlisted_kind) = ctx.explorer_allowlisted {
                if allowlisted_kind == ExplorerAllowlistedTrayGuid::Bluetooth
                    && open_explorer_allowlisted_fallback(allowlisted_kind).is_ok()
                {
                    return Ok(TrayClickOutcome::Delivered);
                }
                return Ok(silent_exit(TrayClickOutcome::NotFound));
            }
            if focus_existing_tray_window(ctx.expanded_pids) {
                return Ok(TrayClickOutcome::Delivered);
            }
            let pid_uipi =
                uipi_denied || ctx.expanded_pids.iter().any(|&p| is_pid_uipi_restricted(p));
            if pid_uipi {
                Ok(silent_exit(TrayClickOutcome::UipiBlocked))
            } else {
                Ok(silent_exit(TrayClickOutcome::NotFound))
            }
        }
        TrayClickKind::DoubleClick => {
            if wake_tray_application(ctx.effective, resolved_exe, ctx.expanded_pids).is_ok() {
                Ok(TrayClickOutcome::Delivered)
            } else if uipi_denied || ctx.expanded_pids.iter().any(|&p| is_pid_uipi_restricted(p)) {
                Ok(TrayClickOutcome::UipiBlocked)
            } else {
                Ok(TrayClickOutcome::NotFound)
            }
        }
    }
}

struct PreparedClickDispatch {
    baseline_visible: HashSet<isize>,
    expanded_pids: Vec<u32>,
    posted_cleanly: bool,
    relayed_via_explorer: bool,
    uipi_denied: bool,
    target_pid: u32,
    fg_handoff_applied: bool,
    early_outcome: Option<TrayClickOutcome>,
}

#[allow(clippy::too_many_arguments)]
fn prepare_and_dispatch_live_or_unposted(
    item: &TrayIconEntry,
    effective: &mut TrayIconEntry,
    pids: &mut Vec<u32>,
    callback_verified: &mut bool,
    version_verified: &mut bool,
    authoritative_class: &mut bool,
    kind: TrayClickKind,
    cursor_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
    menubar_rect_px: Option<ScreenRectPx>,
    effective_icon_rect: Option<ScreenRectPx>,
    session_gen: u64,
) -> PreparedClickDispatch {
    if effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool()
    {
        let hwnd = HWND(effective.hwnd as *mut c_void);
        let (target_pid, baseline_visible, target_uipi) = supplement_live_owner_metadata(
            effective,
            hwnd,
            pids,
            callback_verified,
            version_verified,
            authoritative_class,
        );
        let expanded_pids = collect_expanded_tree_pids(effective, pids);
        let align_pids: HashSet<u32> = expanded_pids.iter().copied().collect();
        arm_click_align(
            &align_pids,
            menubar_rect_px,
            effective_icon_rect,
            anchor_pt_phys,
            &baseline_visible,
        );

        if !*callback_verified
            && (target_uipi || !*authoritative_class)
            && matches!(kind, TrayClickKind::LeftClick | TrayClickKind::RightClick)
            && try_invoke_tray_icon_uia(effective, kind)
        {
            if menubar_rect_px.is_some() || kind == TrayClickKind::RightClick {
                let _ = invoke_uia_with_stabilizer(&StabilizerBurstArgs {
                    session_gen,
                    effective,
                    kind,
                    menubar_rect_px,
                    icon_rect_px: effective_icon_rect,
                    anchor_pt_phys,
                    tree_pids: &align_pids,
                    baseline_visible: &baseline_visible,
                });
            }
            return PreparedClickDispatch {
                baseline_visible,
                expanded_pids,
                posted_cleanly: false,
                relayed_via_explorer: false,
                uipi_denied: false,
                target_pid,
                fg_handoff_applied: false,
                early_outcome: Some(TrayClickOutcome::Delivered),
            };
        }

        let (posted_cleanly, relayed_via_explorer, uipi_denied, fg_handoff_applied) =
            if effective.callback_message != 0 {
                post_live_callback_messages(&LiveCallbackPost {
                    effective,
                    hwnd,
                    kind,
                    cursor_pt_phys,
                    anchor_pt_phys,
                    target_pid,
                    target_uipi,
                    callback_verified: *callback_verified,
                    authoritative_class: *authoritative_class,
                    item_id: &item.id,
                    item_exe: &item.exe_name,
                })
            } else {
                (false, false, false, false)
            };
        return PreparedClickDispatch {
            baseline_visible,
            expanded_pids,
            posted_cleanly,
            relayed_via_explorer,
            uipi_denied,
            target_pid,
            fg_handoff_applied,
            early_outcome: None,
        };
    }

    let baseline_visible = collect_pre_click_baseline_visible(effective, pids);
    let expanded_pids = collect_expanded_tree_pids(effective, pids);
    let align_pids: HashSet<u32> = expanded_pids.iter().copied().collect();
    arm_click_align(
        &align_pids,
        menubar_rect_px,
        effective_icon_rect,
        anchor_pt_phys,
        &baseline_visible,
    );
    PreparedClickDispatch {
        baseline_visible,
        expanded_pids,
        posted_cleanly: false,
        relayed_via_explorer: false,
        uipi_denied: false,
        target_pid: 0,
        fg_handoff_applied: false,
        early_outcome: None,
    }
}

/// Forwards a left-click, double-click, or right-click at `cursor_pt_phys` with MenuBar popup
/// anchor `anchor_pt_phys`, clamping any resulting tray menu/popup below `menubar_rect_px` and
/// arming automatic outside-click dismissal.
///
/// Protocol invariants (see [`pack_tray_click_messages_with_anchor`]):
/// - every message posted to the owner has `Msg == u_callback_message` — `WM_CONTEXTMENU` /
///   `NIN_SELECT` travel inside `lParam`, never as the window message id;
/// - `NOTIFYICON_VERSION_4` packing is selected by exact `== 4` equality only (`uVersion` shares
///   a union with the balloon `uTimeout`); every other value uses the legacy layout;
/// - a real cross-thread foreground handoff ([`force_grant_tray_foreground`]) precedes the first
///   message so `TrackPopupMenu` owns a genuine foreground context (menus dismiss on outside
///   clicks and never flash away);
/// - on `ERROR_ACCESS_DENIED` (UIPI-elevated owner) the click is relayed through explorer's own
///   `ToolbarWindow32` button ([`relay_tray_click_via_explorer_toolbar`]);
/// - the native app owns 100% of its menu / flyout lifetime: nothing is ever launched and no
///   shell-drawn substitute menu exists.
pub fn forward_tray_click_with_anchor(
    item: &TrayIconEntry,
    kind: TrayClickKind,
    cursor_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
) -> Result<TrayClickOutcome> {
    let session_gen = cancel_active_tray_popup_guard();
    // Close whatever menu the PREVIOUS tray owner is still showing (Steam / CEF custom menus do
    // not observe `WM_ACTIVATE`): `WM_CANCELMODE` is what the system posts when a modal loop
    // loses its foreground context.
    cancel_previous_tray_menu_owner();
    sync_tray_click_anchor_rect(&item.id, anchor_pt_phys, menubar_rect_px, icon_rect_px);
    unsafe {
        if !GetCapture().0.is_null() {
            let _ = ReleaseCapture();
        }
    }

    let PreparedClickTarget {
        mut effective,
        resolved_exe,
        explorer_allowlisted,
        mut pids,
        mut callback_verified,
        mut version_verified,
        mut authoritative_class,
    } = resolve_click_target_entry(item);

    let effective_icon_rect = menubar_rect_px
        .filter(|b| !b.is_empty())
        .map(|_| synthesize_click_anchor_rect(anchor_pt_phys, menubar_rect_px, icon_rect_px))
        .or(icon_rect_px);
    let published_anchor_rect =
        synthesize_click_anchor_rect(anchor_pt_phys, menubar_rect_px, effective_icon_rect);
    super::super::tap_rects::publish_tray_anchor_rect(
        effective.hwnd,
        effective.uid,
        effective.guid.as_deref(),
        published_anchor_rect,
    );

    let initial_fg = unsafe { GetForegroundWindow() };
    let pre_notify_seq = PROXY_NOTIFY_SEQ.load(Ordering::Acquire);
    let dispatched = prepare_and_dispatch_live_or_unposted(
        item,
        &mut effective,
        &mut pids,
        &mut callback_verified,
        &mut version_verified,
        &mut authoritative_class,
        kind,
        cursor_pt_phys,
        anchor_pt_phys,
        menubar_rect_px,
        effective_icon_rect,
        session_gen,
    );
    if let Some(outcome) = dispatched.early_outcome {
        return Ok(outcome);
    }

    if dispatched.posted_cleanly || dispatched.relayed_via_explorer {
        record_tray_menu_owner(effective.hwnd, dispatched.target_pid);
    }

    if dispatched.relayed_via_explorer {
        let tree_pids: HashSet<u32> = dispatched.expanded_pids.iter().copied().collect();
        let _ = invoke_uia_with_stabilizer(&StabilizerBurstArgs {
            session_gen,
            effective: &effective,
            kind,
            menubar_rect_px,
            icon_rect_px: effective_icon_rect,
            anchor_pt_phys,
            tree_pids: &tree_pids,
            baseline_visible: &dispatched.baseline_visible,
        });
        return Ok(TrayClickOutcome::Delivered);
    }

    let ctx = ClickDispatchCtx {
        effective: &effective,
        kind,
        cursor_pt_phys,
        anchor_pt_phys,
        menubar_rect_px,
        icon_rect_px: effective_icon_rect,
        session_gen,
        callback_verified,
        version_verified,
        authoritative_class,
        explorer_allowlisted,
        expanded_pids: &dispatched.expanded_pids,
        initial_fg,
        pre_notify_seq,
        baseline_visible: &dispatched.baseline_visible,
    };

    if dispatched.posted_cleanly {
        return Ok(handle_posted_click_escalation(&ctx, dispatched.target_pid));
    }

    fallback_unposted_click(
        &ctx,
        &resolved_exe,
        dispatched.uipi_denied,
        dispatched.fg_handoff_applied,
    )
}

/// Forwards a click to a MenuBar tray icon using its physical screen click anchor
/// `(anchor_x_px, anchor_y_px)` from [`compute_tray_click_anchor_pt_phys`] and the icon's
/// physical screen rect. Steps, in order:
/// 1. pins the physical cursor to the icon center when it is not already on the icon
///    ([`ensure_cursor_on_tray_icon`]) so `GetCursorPos()`-based legacy apps anchor correctly;
/// 2. mirrors the icon rect into `Shell_NotifyIconGetRect`;
/// 3. performs the Explorer-style foreground handoff (`AllowSetForegroundWindow` +
///    `SetForegroundWindow(owner)`, never `ShowWindow`);
/// 4. posts the complete click message sequence in **physical screen pixels**.
pub fn forward_tray_click_at_anchor(
    item: &TrayIconEntry,
    kind: TrayClickKind,
    anchor_x_px: i32,
    anchor_y_px: i32,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
) -> Result<TrayClickOutcome> {
    let anchor = (anchor_x_px, anchor_y_px);
    let click_pt_phys = tray_icon_center_pt_phys(icon_rect_px).unwrap_or(anchor);
    if let Some(pinned) = ensure_cursor_on_tray_icon(icon_rect_px, click_pt_phys) {
        crate::logger::log_info(format!(
            "tray click cursor pinned to icon center ({}, {}) id={}",
            pinned.0, pinned.1, item.id
        ));
    }
    forward_tray_click_with_anchor(
        item,
        kind,
        click_pt_phys,
        anchor,
        menubar_rect_px,
        icon_rect_px,
    )
}

/// Forwards a left-click, double-click, or right-click at `cursor_pt_phys` to a live system tray
/// icon via FIFO `PostMessageW` (never `SendNotifyMessageW`), falling back to UIAutomation /
/// safe window focus without spuriously launching executables on `RightClick`.
pub fn forward_tray_click_at(
    item: &TrayIconEntry,
    kind: TrayClickKind,
    cursor_pt_phys: (i32, i32),
) -> Result<TrayClickOutcome> {
    forward_tray_click_with_anchor(item, kind, cursor_pt_phys, cursor_pt_phys, None, None)
}

/// Forwards a left-click, double-click, or right-click to a live system tray icon using the
/// current OS cursor position.
pub fn forward_tray_click(item: &TrayIconEntry, kind: TrayClickKind) -> Result<()> {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    match forward_tray_click_at(item, kind, (pt.x, pt.y))? {
        TrayClickOutcome::Delivered => Ok(()),
        TrayClickOutcome::UipiBlocked => Err(ShellWin32Error::InvalidState(format!(
            "tray icon '{}' is elevated (UIPI blocked)",
            item.tooltip_or_exe_label(Path::new(&item.exe_name))
        ))),
        TrayClickOutcome::NotFound => Err(ShellWin32Error::NotFound(format!(
            "tray icon '{}' has no reachable callback HWND",
            item.tooltip_or_exe_label(Path::new(&item.exe_name))
        ))),
    }
}

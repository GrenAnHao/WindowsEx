//! Target HWND, PID, callback message, and protocol version resolution for anchored tray clicks.

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::PathBuf;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

use super::super::core::probe_toolbar_metadata;
use super::super::enumerate::{
    classify_tray_helper_window_meta, collect_process_windows, probe_notify_icon_hwnd_rect,
    read_hwnd_class, resolve_owner_from_candidates, snapshot_running_processes,
};
use super::super::popup_guard::{
    collect_tray_entry_tree_pids, snapshot_tray_visible_hwnds_with_pids,
};
use super::super::types::{
    DEFAULT_TRAY_CALLBACK_MSG, ExplorerAllowlistedTrayGuid, TrayIconEntry,
    classify_explorer_allowlisted_guid, find_bluetooth_notification_area_hwnd, monotonic_ms_now,
    parse_guid_str, resolve_notify_icon_exe_path,
};
use super::callbacks::{
    is_pid_uipi_restricted, lookup_learned_rect_query_owner, lookup_verified_tray_callback,
    probe_uipi_tray_callback, record_verified_tray_callback,
};
use super::protocol::normalize_tray_protocol_version;
use super::reregister::{
    TRAY_ONDEMAND_REREGISTER_WAIT_MS, forget_tray_reregister_useless, mark_tray_reregister_useless,
    request_tray_apps_reregister_via_proxy, tray_reregister_known_useless,
    wait_for_tray_callback_via_proxy,
};

pub(super) struct PreparedClickTarget {
    pub(super) effective: TrayIconEntry,
    pub(super) resolved_exe: PathBuf,
    pub(super) explorer_allowlisted: Option<ExplorerAllowlistedTrayGuid>,
    pub(super) pids: Vec<u32>,
    pub(super) callback_verified: bool,
    pub(super) version_verified: bool,
    pub(super) authoritative_class: bool,
}

/// Upgrades unverified callback and protocol version metadata from a window-class match without
/// overwriting a previously verified callback.
pub(super) fn apply_helper_class_meta(
    effective: &mut TrayIconEntry,
    callback_verified: bool,
    version_verified: &mut bool,
    cb_msg: u32,
    def_ver: u32,
    is_auth: bool,
) {
    if effective.callback_message == 0
        || (!callback_verified && is_auth && effective.callback_message == DEFAULT_TRAY_CALLBACK_MSG)
    {
        effective.callback_message = cb_msg;
    }
    if effective.version == 0 && def_ver != 0 {
        effective.version = normalize_tray_protocol_version(def_ver);
        if is_auth {
            *version_verified = true;
        }
    }
}

fn try_learn_callback_via_proxy_reregister(
    effective: &mut TrayIconEntry,
    callback_verified: &mut bool,
    version_verified: &mut bool,
) {
    // The callback was never learned (icon registered with Explorer's real tray, or only known
    // from the registry / COM notification): ask every app to re-register through our proxy once
    // (rate-limited) and pick up the exact `uCallbackMessage` / `uVersion` before clicking.
    if *callback_verified || tray_reregister_known_useless(&effective.exe_name) {
        return;
    }
    let now_ms = monotonic_ms_now();
    if !request_tray_apps_reregister_via_proxy(now_ms) {
        return;
    }
    if let Some((v_cb, v_ver, v_ver_ok)) =
        wait_for_tray_callback_via_proxy(effective, now_ms, TRAY_ONDEMAND_REREGISTER_WAIT_MS)
    {
        effective.callback_message = v_cb;
        if v_ver != 0 || v_ver_ok {
            effective.version = normalize_tray_protocol_version(v_ver);
        }
        *callback_verified = true;
        *version_verified = v_ver_ok || effective.version != 0;
        forget_tray_reregister_useless(&effective.exe_name);
        crate::logger::log_info(format!(
            "tray click id={} learned callback via proxy re-registration cb=0x{:x} ver={} verified={}",
            effective.id, v_cb, effective.version, *version_verified
        ));
    } else {
        // The broadcast went out and this owner did not re-register within the wait: it
        // ignores `TaskbarCreated`. Remember that per executable for good, so no later
        // click (in this or any future session) pays the wait — or reshuffles the tray
        // with a broadcast that cannot help — and goes straight to the Explorer-delivered
        // path instead.
        mark_tray_reregister_useless(&effective.exe_name);
        crate::logger::log_info(format!(
            "tray click id={} owner did not re-register after TaskbarCreated ({} ms); falling through",
            effective.id, TRAY_ONDEMAND_REREGISTER_WAIT_MS
        ));
    }
}

pub(super) fn resolve_click_target_entry(item: &TrayIconEntry) -> PreparedClickTarget {
    let resolved_exe = resolve_notify_icon_exe_path(&item.exe_name);
    let parsed_guid = item.guid.as_deref().and_then(parse_guid_str);
    let explorer_allowlisted = classify_explorer_allowlisted_guid(item.guid.as_deref());

    // Re-discover live owner HWND if `item.hwnd` was 0 or closed since the last snapshot.
    let mut effective = item.clone();
    if (effective.hwnd == 0
        || !unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool())
        && let Some((learned_hwnd, learned_uid)) = lookup_learned_rect_query_owner(&effective.id)
    {
        effective.hwnd = learned_hwnd;
        if effective.uid == 0 {
            effective.uid = learned_uid;
        }
    }

    let mut callback_verified = false;
    let mut version_verified_by_table = false;
    if let Some((v_cb, v_ver, v_ver_ok)) = lookup_verified_tray_callback(&effective) {
        effective.callback_message = v_cb;
        if v_ver != 0 || v_ver_ok {
            effective.version = v_ver;
        }
        callback_verified = true;
        version_verified_by_table = v_ver_ok;
    }
    // `uVersion` shares a union with the balloon `uTimeout`: only 0 / 3 / 4 are protocol values,
    // anything else (e.g. 5000 / 10000) is pollution and MUST select the legacy layout.
    effective.version = normalize_tray_protocol_version(effective.version);
    let mut version_verified = version_verified_by_table || effective.version != 0;

    try_learn_callback_via_proxy_reregister(
        &mut effective,
        &mut callback_verified,
        &mut version_verified,
    );

    let mut pids = Vec::new();
    if !resolved_exe.as_os_str().is_empty() {
        let proc_map = snapshot_running_processes();
        pids = proc_map.find_pids(&resolved_exe);
    }

    let mut authoritative_class = callback_verified;
    let hwnd_alive = effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool();
    if !hwnd_alive && !pids.is_empty() {
        if let Some(allowlisted_kind) = explorer_allowlisted {
            if allowlisted_kind == ExplorerAllowlistedTrayGuid::Bluetooth
                && let Some(bt_hwnd) = find_bluetooth_notification_area_hwnd(&pids)
            {
                effective.hwnd = bt_hwnd.0 as isize;
                if effective.callback_message == 0 {
                    effective.callback_message = DEFAULT_TRAY_CALLBACK_MSG;
                }
            }
        } else {
            let pid_set: HashSet<u32> = pids.iter().copied().collect();
            let win_map = collect_process_windows(&pid_set);
            let uid_probe = (effective.uid != 0).then_some(effective.uid);
            if let Some(found) =
                resolve_owner_from_candidates(&pids, uid_probe, parsed_guid, &win_map)
            {
                effective.hwnd = found.hwnd;
                effective.uid = found.uid;
                apply_helper_class_meta(
                    &mut effective,
                    callback_verified,
                    &mut version_verified,
                    found.callback_message,
                    found.version,
                    found.authoritative_class,
                );
                authoritative_class |= found.authoritative_class;
            }
        }
    }

    PreparedClickTarget {
        effective,
        resolved_exe,
        explorer_allowlisted,
        pids,
        callback_verified,
        version_verified,
        authoritative_class,
    }
}

pub(super) fn collect_pre_click_baseline_visible(
    effective: &TrayIconEntry,
    pids: &[u32],
) -> HashSet<isize> {
    let mut pre_click_pids = collect_tray_entry_tree_pids(effective);
    for &p in pids {
        if p != 0 {
            pre_click_pids.insert(p);
        }
    }
    snapshot_tray_visible_hwnds_with_pids(&pre_click_pids)
}

pub(super) fn supplement_live_owner_metadata(
    effective: &mut TrayIconEntry,
    hwnd: HWND,
    pids: &mut Vec<u32>,
    callback_verified: &mut bool,
    version_verified: &mut bool,
    authoritative_class: &mut bool,
) -> (u32, HashSet<isize>, bool) {
    // Supplement uid / callback_message from the Explorer rect probe + ToolbarWindow32, and
    // take the authoritative `uVersion` (0 / 3 / 4) from ToolbarWindow32 `TRAYDATA` whenever
    // it has not been proven yet — even when the callback message was already verified via
    // `WM_COPYDATA` (`NIM_ADD` / `NIM_MODIFY` never carry a trustworthy `uVersion`). The
    // explorer toolbar anchor for the UIPI relay bridge is learned in the same single probe.
    let needs_toolbar_probe =
        !*callback_verified || !*version_verified || effective.source_toolbar_hwnd == 0;
    let toolbar_meta = if needs_toolbar_probe {
        if effective.uid == 0
            && let Some(verified_uid) = probe_notify_icon_hwnd_rect(hwnd, None)
        {
            effective.uid = verified_uid;
        }
        probe_toolbar_metadata(effective.hwnd, effective.uid)
    } else {
        None
    };
    if let Some(meta) = toolbar_meta {
        if meta.callback_message != 0 && !*callback_verified {
            effective.callback_message = meta.callback_message;
            *callback_verified = true;
            *authoritative_class = true;
        }
        if !*version_verified {
            effective.version = normalize_tray_protocol_version(meta.version);
            *version_verified = true;
        }
        if meta.source_toolbar_hwnd != 0 && meta.toolbar_command_id != 0 {
            effective.source_toolbar_hwnd = meta.source_toolbar_hwnd;
            effective.toolbar_command_id = meta.toolbar_command_id;
        }
        if *callback_verified {
            record_verified_tray_callback(
                &effective.id,
                effective.hwnd,
                effective.uid,
                effective.callback_message,
                effective.version,
                true,
            );
        }
    } else if !*callback_verified {
        let cls = read_hwnd_class(hwnd);
        if let Some((_, cb_msg, def_ver, is_auth)) =
            classify_tray_helper_window_meta(&cls, false, false, 0, 0)
        {
            apply_helper_class_meta(
                effective,
                *callback_verified,
                version_verified,
                cb_msg,
                def_ver,
                is_auth,
            );
            *authoritative_class |= is_auth;
        }
    }

    let mut target_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut target_pid));
    }
    if target_pid != 0 && !pids.contains(&target_pid) {
        pids.push(target_pid);
    }

    let baseline_visible = collect_pre_click_baseline_visible(effective, pids);

    let target_uipi = is_pid_uipi_restricted(target_pid);
    if target_uipi
        && !*callback_verified
        && let Some(cb) = probe_uipi_tray_callback(hwnd, effective.uid)
    {
        effective.callback_message = cb;
        *callback_verified = true;
        *authoritative_class = true;
        record_verified_tray_callback(
            &effective.id,
            effective.hwnd,
            effective.uid,
            cb,
            effective.version,
            false,
        );
    }

    (target_pid, baseline_visible, target_uipi)
}

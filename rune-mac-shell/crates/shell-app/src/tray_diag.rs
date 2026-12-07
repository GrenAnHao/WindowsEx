//! Read-only `--list-tray` System Tray diagnostic for `shell-app`.
//!
//! Walks every `ToolbarWindow32` container under Explorer's `Shell_TrayWnd` and
//! `NotifyIconOverflowWindow` exactly like the live tracker does, classifies **every** raw button
//! (`Kept(Pinned|Collapsible)` / `Filtered(reason)`), decodes icons through the full fallback chain,
//! resolves registry `IsPromoted`, and prints one grep-friendly line per button. It never hides the
//! taskbar, registers AppBars, alters the work area, or writes anything to the registry.

use shell_win32::{
    NisRowDiag, NisScanDiag, TrayButtonDiag, TrayButtonOutcome, TrayIconEntry, TrayScanner,
    TrayToolbarContainer, TrayToolbarScanDiag, diagnose_notify_icon_settings,
    diagnose_toolbar_tray_buttons,
};

/// Exit code when no tray containers could be found (Explorer shell not running).
pub const LIST_TRAY_EXIT_NO_CONTAINERS: i32 = 2;

fn container_slug(container: TrayToolbarContainer) -> &'static str {
    match container {
        TrayToolbarContainer::SysPagerPromoted => "SysPagerPromoted",
        TrayToolbarContainer::TrayNotifyDirect => "TrayNotifyDirect",
        TrayToolbarContainer::OverflowWindow => "OverflowWindow",
    }
}

fn fmt_hex_u32(v: u32) -> String {
    format!("0x{v:08X}")
}

fn fmt_hwnd(v: isize) -> String {
    format!("0x{v:08X}")
}

fn fmt_raw_hwnd(v: u64) -> String {
    format!("0x{v:016X}")
}

/// Quotes `s` into a compact JSON-ish string (escapes backslash and double quote, collapses
/// control characters / newlines into spaces) so one button always prints on exactly one line.
fn quote_one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' | '\t' => out.push(' '),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn outcome_slug(outcome: TrayButtonOutcome) -> String {
    match outcome {
        TrayButtonOutcome::Kept { is_promoted } => {
            if is_promoted { "Kept(Pinned)".into() } else { "Kept(Collapsible)".into() }
        }
        TrayButtonOutcome::Filtered(reason) => format!("Filtered({reason})"),
    }
}

fn fmt_button(b: &TrayButtonDiag) -> String {
    let identity = match b.identity_kind {
        shell_win32::TrayIdentityKind::ExePath => format!("exe={}", quote_one_line(&b.identity)),
        shell_win32::TrayIdentityKind::WindowClass => {
            format!("class_identity={}", quote_one_line(&b.identity))
        }
        shell_win32::TrayIdentityKind::None => "identity=none".to_string(),
    };
    let icon = match b.icon_size {
        Some((w, h)) => format!("{w}x{h} opaque={:.3}", b.icon_opaque_ratio),
        None => "none opaque=0.000".to_string(),
    };
    let class_field = format!("class={}", quote_one_line(&b.class_name));
    let fs_state_hex = format!("0x{:02X}", b.fs_state);
    let hicon_hex = if b.h_icon == 0 {
        "0x0".to_string()
    } else {
        fmt_hwnd(b.h_icon)
    };
    let reg_promoted = match b.reg_is_promoted {
        Some(true) => "1".to_string(),
        Some(false) => "0".to_string(),
        None => "-".to_string(),
    };
    let reg = match b.reg_subkey.as_deref() {
        Some(key) => format!(
            "reg={} reg_promoted={reg_promoted} reg_tip={}",
            quote_one_line(key),
            quote_one_line(b.reg_initial_tooltip.as_deref().unwrap_or(""))
        ),
        None => "reg=- reg_promoted=- reg_tip=\"\"".to_string(),
    };
    format!(
        "#{:02} [{}] container={} btn={} hwnd={} raw_hwnd={} valid={} pid={} {} {} uid={} cb={} ver={} fs_state={} dw_state={} hicon={} icon={} {} tooltip={}",
        b.button_index,
        outcome_slug(b.outcome),
        container_slug(b.container),
        b.button_index,
        fmt_hwnd(b.owner_hwnd),
        fmt_raw_hwnd(b.raw_owner_hwnd),
        b.hwnd_valid,
        b.owner_pid,
        identity,
        class_field,
        b.uid,
        fmt_hex_u32(b.callback_message),
        b.version,
        fs_state_hex,
        fmt_hex_u32(b.dw_state),
        hicon_hex,
        icon,
        reg,
        quote_one_line(&b.tooltip),
    )
}

/// Formats the complete `--list-tray` report (pure; unit-tested).
pub fn format_tray_diag_report(diag: &TrayToolbarScanDiag) -> String {
    let mut out = String::new();
    let (pinned, collapsible, filtered) = diag.counts();
    let kept_without_icon = diag
        .buttons
        .iter()
        .filter(|b| matches!(b.outcome, TrayButtonOutcome::Kept { .. }) && b.icon_size.is_none())
        .count();
    out.push_str(&format!(
        "[list-tray] explorer_pid={} toolbar_host_pid={} scan_us={} containers={} buttons={} kept={}(pinned={pinned},collapsible={collapsible}) filtered={filtered} kept_without_icon={kept_without_icon} merges={}\n",
        diag.explorer_pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
        diag.explorer_toolbar_pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
        diag.scan_micros,
        diag.toolbars.len(),
        diag.buttons.len(),
        pinned + collapsible,
        diag.merges.len(),
    ));
    for (idx, tb) in diag.toolbars.iter().enumerate() {
        out.push_str(&format!(
            "[list-tray] container #{idx} hwnd={} kind={} buttons={} wow64={} ancestry=\"{}\"\n",
            fmt_hwnd(tb.hwnd),
            container_slug(tb.container),
            tb.button_count,
            tb.is_wow64_host,
            tb.ancestry
        ));
    }
    for b in &diag.buttons {
        out.push_str(&format!("[list-tray] {}\n", fmt_button(b)));
    }
    for m in &diag.merges {
        let absorbed: Vec<&'static str> = m.absorbed_from.iter().copied().map(container_slug).collect();
        out.push_str(&format!(
            "[list-tray] merge hwnd={} uid={} kept={} absorbed=[{}] preferred={}\n",
            fmt_hwnd(m.owner_hwnd),
            m.uid,
            container_slug(m.kept_container),
            absorbed.join(","),
            m.preferred_source.map(container_slug).unwrap_or("-")
        ));
    }
    for (idx, item) in diag.merged.iter().enumerate() {
        let icon_desc = item.icon.as_ref().map_or_else(
            || "none".to_string(),
            |ic| {
                format!(
                    "{}x{} opaque={:.3}",
                    ic.width,
                    ic.height,
                    shell_win32::icon_opaque_ratio(Some(ic))
                )
            },
        );
        out.push_str(&format!(
            "[list-tray] final #{idx:02} {} hwnd={} uid={} promoted={} hicon={} icon={} exe={} tooltip={}\n",
            if item.is_promoted { "Pinned" } else { "Collapsible" },
            fmt_hwnd(item.owner_hwnd),
            item.uid,
            item.is_promoted,
            if item.hicon == 0 { "0x0".to_string() } else { fmt_hwnd(item.hicon) },
            icon_desc,
            quote_one_line(&item.exe_path),
            quote_one_line(&item.tooltip),
        ));
    }
    out
}

fn fmt_bool(v: bool) -> &'static str {
    if v { "1" } else { "0" }
}

fn fmt_nis_row(idx: usize, b: &NisRowDiag) -> String {
    let outcome = match b.filter_reason {
        None if b.effective_promoted => "Kept(Pinned)".to_string(),
        None => "Kept(Collapsible)".to_string(),
        Some(reason) => format!("Filtered({reason})"),
    };
    let icon = match b.icon_size {
        Some((w, h)) => format!("{w}x{h} opaque={:.3}", b.icon_opaque_ratio),
        None => "none opaque=0.000".to_string(),
    };
    let reg_promoted = match b.reg_is_promoted {
        Some(true) => "1".to_string(),
        Some(false) => "0".to_string(),
        None => "-".to_string(),
    };
    let guid = b
        .guid
        .as_deref()
        .map(quote_one_line)
        .unwrap_or_else(|| "-".to_string());
    let exe_field = format!("exe={}", quote_one_line(&b.exe_path));
    let tip_field = format!("tip={}", quote_one_line(&b.initial_tooltip));
    format!(
        "nis #{idx:02} [{}] reg=\"{}\" {} uid={} guid={} reg_promoted={} ui_order={} hwnd={} rect={} uia={} helper={} dedicated={} process_live={} snapshot={} icon={} allowlisted={} {}",
        outcome,
        b.reg_key,
        exe_field,
        b.uid,
        guid,
        reg_promoted,
        b.ui_order.map_or("-".to_string(), |o| o.to_string()),
        fmt_hwnd(b.owner_hwnd),
        fmt_bool(b.rect_verified),
        fmt_bool(b.uia_verified),
        fmt_bool(b.helper_verified),
        fmt_bool(b.dedicated_tray_verified),
        fmt_bool(b.process_live_verified),
        fmt_bool(b.has_icon_snapshot),
        icon,
        fmt_bool(b.explorer_allowlisted),
        tip_field,
    )
}

/// Formats the Tier-1 (`NotifyIconSettings` registry) section of the `--list-tray` report (pure).
pub fn format_nis_diag_report(diag: &NisScanDiag) -> String {
    let mut out = String::new();
    let included = diag.rows.iter().filter(|r| r.included).count();
    let pinned = diag
        .rows
        .iter()
        .filter(|r| r.included && r.effective_promoted)
        .count();
    let excluded = diag.rows.len() - included;
    let without_icon = diag
        .rows
        .iter()
        .filter(|r| r.included && r.icon_size.is_none())
        .count();
    out.push_str(&format!(
        "[list-tray] nis explorer_reachable={} tray_rendering={} show_all={} uia_hints={} rows={} included={}(pinned={pinned},collapsible={}) excluded={excluded} included_without_icon={without_icon} scan_us={}\n",
        fmt_bool(diag.explorer_reachable),
        fmt_bool(diag.explorer_tray_rendering),
        fmt_bool(diag.show_all_tray_icons),
        diag.uia_hint_count,
        diag.rows.len(),
        included,
        included.saturating_sub(pinned),
        diag.scan_micros,
    ));
    if !diag.explorer_tray_rendering {
        out.push_str(
            "[list-tray] nis NOTE Explorer Shell_TrayWnd is hidden right now: rect/uia proofs are unavailable for every row; the live tracker falls back to helper/dedicated/process_live proofs and keeps registry rows across TaskbarCreated re-registration.\n",
        );
    }
    for (idx, row) in diag.rows.iter().enumerate() {
        out.push_str(&format!("[list-tray] {}\n", fmt_nis_row(idx, row)));
    }
    out
}

/// Formats real-time `TrayScanner` frame metadata (`frame_revision`, `frame_hash`, `is_blank`,
/// `is_blinking`) as one grep-friendly line per live [`TrayIconEntry`] (pure; unit-tested).
pub fn format_realtime_tray_report(entries: &[TrayIconEntry]) -> String {
    let mut out = String::new();
    let blinking_count = entries.iter().filter(|e| e.is_blinking).count();
    let blank_count = entries.iter().filter(|e| e.is_blank_frame).count();
    out.push_str(&format!(
        "[list-tray] realtime slots={} blinking={} blank={}\n",
        entries.len(),
        blinking_count,
        blank_count,
    ));
    for (idx, entry) in entries.iter().enumerate() {
        out.push_str(&format!(
            "[list-tray] rt #{idx:02} {} id={} hwnd={} uid={} rev={} hash=0x{:016X} blank={} blinking={} tooltip={}\n",
            if entry.is_promoted { "Pinned" } else { "Collapsible" },
            quote_one_line(&entry.id),
            fmt_hwnd(entry.hwnd),
            entry.uid,
            entry.frame_revision,
            entry.frame_hash,
            fmt_bool(entry.is_blank_frame),
            fmt_bool(entry.is_blinking),
            quote_one_line(&entry.tooltip),
        ));
    }
    out
}

/// Runs the `--list-tray` diagnostic and prints the report to stdout. Returns the process exit code
/// (`0` when at least one tray source produced rows, [`LIST_TRAY_EXIT_NO_CONTAINERS`] when neither a
/// `ToolbarWindow32` container nor a live `NotifyIconSettings` row exists).
pub fn run_list_tray_diagnostic() -> i32 {
    let diag = diagnose_toolbar_tray_buttons(true);
    let nis = diagnose_notify_icon_settings();
    let mut scanner = TrayScanner::new(32);
    let rt_poll = scanner.poll_live(1);
    let mut report = format_tray_diag_report(&diag);
    report.push_str(&format_nis_diag_report(&nis));
    report.push_str(&format_realtime_tray_report(&rt_poll.entries));
    print!("{report}");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    if diag.toolbars.is_empty() && nis.rows.is_empty() {
        eprintln!(
            "[list-tray] no ToolbarWindow32 tray containers and no live NotifyIconSettings rows found (is Explorer shell running?)"
        );
        return LIST_TRAY_EXIT_NO_CONTAINERS;
    }
    0
}

#[cfg(test)]
mod tests;

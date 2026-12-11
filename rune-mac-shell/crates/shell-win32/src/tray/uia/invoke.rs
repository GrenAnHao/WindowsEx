use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Accessibility::{
    IUIAutomationElement, IUIAutomationElement3, IUIAutomationExpandCollapsePattern,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, TreeScope_Descendants,
    UIA_ExpandCollapsePatternId, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId,
};
use windows::core::{GUID, Interface};

use super::super::enumerate::sanitize_tray_tooltip;
use super::super::proxy::last_committed_tray_entries;
use super::super::types::{TrayClickKind, TrayIconEntry, parse_guid_str};
use super::client::with_thread_tray_uia;
use super::hints::collect_explorer_uia_host_hwnds;
use super::labels::{
    learned_overflow_tray_labels, learned_tray_labels_by_exe, load_persisted_tray_labels_once,
    normalized_exe_label_key, persist_tray_label,
};
use super::matching::{
    explorer_tray_icon_rect_direct, fold_alnum_lower, is_uia_tray_icon_element,
    tray_uia_label_matches, tray_uia_rect_matches, uia_match_exe_stem,
};
use super::native_show::{
    NativeTrayShow, TRAY_UIA_OVERFLOW_FAST_POLL_MS, TRAY_UIA_OVERFLOW_POLL_MS,
    TRAY_UIA_OVERFLOW_WAIT_MS, overflow_flyout_uia_diagnostics, schedule_overflow_flyout_collapse,
};

/// Attempts to invoke a live Windows 11 `NotifyIconView` XAML element via UIAutomation
/// (`Shell_TrayWnd` and `TopLevelWindowForOverflowXamlIsland`, even when hidden via `SW_HIDE`).
///
/// Note: `explorer.exe` hosts these XAML islands with shell privileges that bypass cross-process
/// UIPI restrictions when invoking elevated (`High IL`) tray applications and knows every
/// application's exact registered `uCallbackMessage` and `uVersion`.
pub(in crate::tray) fn try_invoke_tray_icon_uia(item: &TrayIconEntry, kind: TrayClickKind) -> bool {
    let host_hwnds = collect_explorer_uia_host_hwnds();
    if try_invoke_tray_icon_uia_in_hosts(item, kind, &host_hwnds) {
        return true;
    }
    // Hidden taskbar / overflow icons: present Explorer's taskbar and, when needed, the
    // overflow flyout transparently so the XAML islands load their UIA trees.
    try_invoke_tray_icon_uia_via_explorer(item, kind)
}

struct ExplorerTargetMatch<'a> {
    exe_stem: &'a str,
    ident_guid: GUID,
    learned_label: Option<&'a str>,
}

fn load_learned_tray_label(item: &TrayIconEntry) -> Option<String> {
    load_persisted_tray_labels_once();
    learned_overflow_tray_labels()
        .read()
        .ok()
        .and_then(|map| map.get(&(item.hwnd, item.uid)).cloned())
        .or_else(|| {
            let key = normalized_exe_label_key(&item.exe_name);
            learned_tray_labels_by_exe()
                .read()
                .ok()
                .and_then(|map| map.get(&key).cloned())
        })
}

fn try_invoke_primary_taskbar_tray_icon(
    ctx: &mut NativeTrayShow,
    item: &TrayIconEntry,
    kind: TrayClickKind,
    target: &ExplorerTargetMatch<'_>,
) -> bool {
    let started = Instant::now();
    let mut expected_rect: Option<RECT> = None;
    let mut fast_polls = 0u32;
    let mut populated_unmatched_polls = 0u32;
    loop {
        ctx.ensure_primary_content_bridge();
        if expected_rect.is_none() {
            expected_rect = explorer_tray_icon_rect_direct(item.hwnd, item.uid, target.ident_guid);
        }
        let icons = collect_host_tray_icons(ctx.primary_hwnd());
        let icons_seen = icons.len();
        let metas: Vec<UiaTrayIconMeta> = icons.iter().map(|i| i.meta.clone()).collect();
        if let Some(index) = select_direct_tray_icon_index(
            &metas,
            item,
            target.exe_stem,
            expected_rect,
            target.learned_label,
        ) {
            let invoked = invoke_uia_tray_icon(&icons[index], item, kind);
            crate::logger::log_info(format!(
                "tray click id={} kind={kind:?} explorer-delivered via transparent primary taskbar -> {invoked} ({} ms, icons={icons_seen}, explorer_rect={expected_rect:?})",
                item.id,
                started.elapsed().as_millis(),
            ));
            return invoked;
        }
        if !icons.is_empty() && expected_rect.is_none() {
            populated_unmatched_polls += 1;
            if populated_unmatched_polls >= 4 {
                return false;
            }
        }
        let budget_ms = if expected_rect.is_some() { 350 } else { 240 };
        if started.elapsed() >= Duration::from_millis(budget_ms) {
            return false;
        }
        thread::sleep(Duration::from_millis(if fast_polls < 16 {
            fast_polls += 1;
            TRAY_UIA_OVERFLOW_FAST_POLL_MS
        } else {
            15
        }));
    }
}

fn try_invoke_overflow_flyout_tray_icon(
    ctx: &mut NativeTrayShow,
    item: &TrayIconEntry,
    kind: TrayClickKind,
    target: &ExplorerTargetMatch<'_>,
    known_entries: &[TrayIconEntry],
    started: Instant,
) -> (bool, bool) {
    let Some((overflow_hwnd, opened_by_explorer)) = ctx.open_overflow_flyout() else {
        crate::logger::log_info(format!(
            "tray click id={} kind={kind:?} explorer-delivered overflow: flyout unavailable ({} ms, taskbar was visible={})",
            item.id,
            started.elapsed().as_millis(),
            ctx.primary_was_visible
        ));
        return (false, false);
    };
    let mut expected_rect: Option<RECT> = None;
    let mut invoked = false;
    let mut icons_seen = 0usize;
    let mut unmatched = 0usize;
    let mut fast_polls = 0u32;
    let mut last_diagnostics = String::new();
    let mut diagnostic_polls = 0u32;
    while !invoked && started.elapsed() < Duration::from_millis(TRAY_UIA_OVERFLOW_WAIT_MS) {
        if expected_rect.is_none()
            && let Some(rc) = explorer_tray_icon_rect_direct(item.hwnd, item.uid, target.ident_guid)
        {
            expected_rect = Some(rc);
        }
        let icons = collect_host_tray_icons(ctx.overflow_hwnd().unwrap_or_default());
        icons_seen = icons.len();
        if icons.is_empty() && diagnostic_polls < 4 {
            diagnostic_polls += 1;
            last_diagnostics = overflow_flyout_uia_diagnostics(overflow_hwnd);
            thread::sleep(Duration::from_millis(60));
        }
        let (selected, unmatched_count) = select_overflow_tray_icon_index(
            &icons,
            item,
            target.exe_stem,
            expected_rect,
            target.learned_label,
            known_entries,
        );
        unmatched = unmatched_count;
        if let Some(index) = selected {
            // Exactly one Explorer-faithful action per click — never a retry burst.
            invoked = invoke_uia_tray_icon(&icons[index], item, kind);
            break;
        }
        thread::sleep(Duration::from_millis(if fast_polls < 24 {
            fast_polls += 1;
            TRAY_UIA_OVERFLOW_FAST_POLL_MS
        } else {
            TRAY_UIA_OVERFLOW_POLL_MS
        }));
    }
    ctx.hide_overflow_flyout();
    crate::logger::log_info(format!(
        "tray click id={} kind={kind:?} explorer-delivered via transparent overflow flyout -> {invoked} ({} ms, taskbar was visible={}, opened by Explorer={opened_by_explorer}, icons={icons_seen}, unmatched={unmatched}, explorer_rect={expected_rect:?}, flyout[{}])",
        item.id,
        started.elapsed().as_millis(),
        ctx.primary_was_visible,
        if invoked { String::new() } else { last_diagnostics }
    ));
    (invoked, opened_by_explorer)
}

/// Explorer-delivered click for an icon whose registration we never observed.
///
/// Explorer knows every icon's exact `uCallbackMessage` / `uVersion` and holds the shell
/// privileges to reach elevated apps, so letting IT deliver the click is the only correct path
/// for an app that ignores `TaskbarCreated` (Delphi / VCL tray agents such as `xgTrayIcon.exe`).
/// The icon lives either pinned on `Shell_TrayWnd` or in the NotifyIcon overflow flyout, whose
/// XAML islands expose a UIA tree only while their windows AND island host children are visible.
/// Under the shell Explorer's taskbar is in `ABS_AUTOHIDE` and hidden, so the sequence is: borrow
/// the keep-hidden guard ([`crate::explorer_guard::with_native_tray_borrow`]), present Explorer's
/// taskbar, try the primary taskbar first, otherwise present the flyout window and both island
/// hosts **rendered fully transparent** (`WS_EX_LAYERED`, alpha 0 — invisible to the user),
/// locate the element, perform the Explorer-faithful UIA action, and hide everything again.
fn try_invoke_tray_icon_uia_via_explorer(item: &TrayIconEntry, kind: TrayClickKind) -> bool {
    let exe_stem = uia_match_exe_stem(item.guid.as_deref(), &item.exe_name);
    if item.tooltip.trim().is_empty() && exe_stem.is_empty() && item.guid.is_none() {
        return false;
    }
    let ident_guid = item
        .guid
        .as_deref()
        .and_then(parse_guid_str)
        .unwrap_or_default();
    let learned_label = load_learned_tray_label(item);
    let target = ExplorerTargetMatch {
        exe_stem,
        ident_guid,
        learned_label: learned_label.as_deref(),
    };
    // `(delivered, opened_by_explorer)`
    let run = || -> (bool, bool) {
        let started = Instant::now();
        let Some(mut ctx) = NativeTrayShow::enter() else {
            crate::logger::log_info(format!(
                "tray click id={} kind={kind:?} explorer-delivered UIA: no Explorer taskbar",
                item.id
            ));
            return (false, false);
        };
        if try_invoke_primary_taskbar_tray_icon(&mut ctx, item, kind, &target) {
            return (true, false);
        }
        let known_entries: Vec<TrayIconEntry> = last_committed_tray_entries()
            .read()
            .map(|snapshot| snapshot.clone())
            .unwrap_or_default();
        try_invoke_overflow_flyout_tray_icon(&mut ctx, item, kind, &target, &known_entries, started)
    };

    let (invoked, opened_by_explorer) = if crate::explorer_guard::are_shell_taskbars_hidden() {
        crate::explorer_guard::with_native_tray_borrow(run)
    } else {
        run()
    };
    if invoked && opened_by_explorer {
        schedule_overflow_flyout_collapse(item);
    }
    invoked
}

/// Pure metadata of one UIA `NotifyIconView` element (separable from the COM element for unit tests).
#[derive(Clone, Debug, PartialEq)]
pub(in crate::tray) struct UiaTrayIconMeta {
    pub(in crate::tray) auto_id: String,
    pub(in crate::tray) raw_name: String,
    pub(in crate::tray) rect: Option<RECT>,
}

/// One live `NotifyIconView` element inside an Explorer XAML host, in display order.
struct UiaTrayIcon {
    el: IUIAutomationElement,
    meta: UiaTrayIconMeta,
}

fn collect_host_tray_icons(host: HWND) -> Vec<UiaTrayIcon> {
    let mut icons: Vec<UiaTrayIcon> = Vec::new();
    if host.0.is_null() {
        return icons;
    }
    with_thread_tray_uia(|uia, cond| {
        let Ok(root) = (unsafe { uia.ElementFromHandle(host) }) else {
            return;
        };
        let Ok(els) = (unsafe { root.FindAll(TreeScope_Descendants, cond) }) else {
            return;
        };
        let n = unsafe { els.Length() }.unwrap_or(0).min(1024);
        for i in 0..n {
            let el = match unsafe { els.GetElement(i) } {
                Ok(el) => el,
                Err(_) => continue,
            };
            let class_name = unsafe { el.CurrentClassName() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let auto_id = unsafe { el.CurrentAutomationId() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let raw_name = unsafe { el.CurrentName() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let class_lower = class_name.to_ascii_lowercase();
            let auto_lower = auto_id.to_ascii_lowercase();
            let name_lower = sanitize_tray_tooltip(&raw_name).to_ascii_lowercase();
            if !is_uia_tray_icon_element(&class_lower, &auto_lower, &name_lower) {
                continue;
            }
            let rect = unsafe { el.CurrentBoundingRectangle() }.ok();
            icons.push(UiaTrayIcon {
                el,
                meta: UiaTrayIconMeta {
                    auto_id,
                    raw_name,
                    rect,
                },
            });
        }
    });
    icons
}

/// Pure direct-match selector for a `NotifyIconView` list:
/// Priority: Explorer's exact rect -> tooltip / exe stem / GUID -> learned label.
pub(in crate::tray) fn select_direct_tray_icon_index(
    icons: &[UiaTrayIconMeta],
    item: &TrayIconEntry,
    exe_stem: &str,
    expected_rect: Option<RECT>,
    learned_label: Option<&str>,
) -> Option<usize> {
    if let Some(rc) = expected_rect
        && let Some(index) = icons
            .iter()
            .position(|icon| icon.rect.is_some_and(|r| tray_uia_rect_matches(rc, r)))
    {
        return Some(index);
    }
    let learned_label = learned_label.map(sanitize_tray_tooltip);
    icons.iter().position(|icon| {
        tray_uia_label_matches(
            item.guid.as_deref(),
            &item.tooltip,
            exe_stem,
            &icon.auto_id,
            &icon.raw_name,
        ) || learned_label
            .as_deref()
            .is_some_and(|l| !l.is_empty() && *l == sanitize_tray_tooltip(&icon.raw_name))
    })
}

/// Pure selection of the flyout element for `item`; returns `(index, unmatched_element_count)`.
///
/// Priority: Explorer's own rect -> the item's label (tooltip / executable stem / learned label)
/// -> order matching between label anchors ([`match_overflow_entry_by_anchors`]). Never guesses.
fn select_overflow_tray_icon_index(
    icons: &[UiaTrayIcon],
    item: &TrayIconEntry,
    exe_stem: &str,
    expected_rect: Option<RECT>,
    learned_label: Option<&str>,
    known_entries: &[TrayIconEntry],
) -> (Option<usize>, usize) {
    let metas: Vec<UiaTrayIconMeta> = icons.iter().map(|icon| icon.meta.clone()).collect();
    if let Some(index) =
        select_direct_tray_icon_index(&metas, item, exe_stem, expected_rect, learned_label)
    {
        return (Some(index), 0);
    }
    if item.is_promoted || known_entries.is_empty() {
        return (None, icons.len());
    }
    // Which OTHER committed entry does every flyout element correspond to (label wise)?
    let matched: Vec<Option<&TrayIconEntry>> = icons
        .iter()
        .map(|icon| {
            known_entries.iter().find(|other| {
                other.id != item.id
                    && tray_uia_label_matches(
                        other.guid.as_deref(),
                        &other.tooltip,
                        uia_match_exe_stem(other.guid.as_deref(), &other.exe_name),
                        &icon.meta.auto_id,
                        &icon.meta.raw_name,
                    )
            })
        })
        .collect();
    let unmatched = matched.iter().filter(|m| m.is_none()).count();
    let overflow_order: Vec<&str> = known_entries
        .iter()
        .filter(|other| other.is_visible && !other.is_promoted)
        .map(|other| other.id.as_str())
        .collect();
    let matched_ids: Vec<Option<&str>> = matched
        .iter()
        .map(|m| m.map(|other| other.id.as_str()))
        .collect();
    // A registry-only icon's tooltip is a placeholder (empty or just its executable stem).
    let exe_stem_folded = fold_alnum_lower(exe_stem);
    let target_label_unknown = item.tooltip.trim().is_empty()
        || (!exe_stem_folded.is_empty()
            && fold_alnum_lower(&sanitize_tray_tooltip(&item.tooltip)) == exe_stem_folded);
    let named: Vec<bool> = icons
        .iter()
        .map(|icon| !sanitize_tray_tooltip(&icon.meta.raw_name).trim().is_empty())
        .collect();
    let selected = match_overflow_entry_by_anchors(
        &matched_ids,
        &named,
        &overflow_order,
        &item.id,
        target_label_unknown,
    );
    if selected.is_none() {
        // Diagnostic trail of a refused order match (never a guess): the flyout as Explorer shows
        // it, what each element label-matched, and which of our entries Explorer hosts.
        let flyout: Vec<String> = icons
            .iter()
            .zip(matched_ids.iter())
            .map(|(icon, m)| format!("{:?}->{}", icon.meta.raw_name, m.unwrap_or("-")))
            .collect();
        crate::logger::log_info(format!(
            "tray click id={} overflow order match refused: flyout={flyout:?} order={overflow_order:?}",
            item.id
        ));
    }
    (selected, unmatched)
}

/// Order matching between the flyout's elements and our committed overflow entries. `matched[f]`
/// is the committed entry a flyout element already corresponds to by label (an anchor), `order`
/// our committed non-promoted entries in Explorer's display order. The target is located by its
/// nearest anchors on both sides: the flyout elements strictly between those anchors must be
/// exactly as many as, and all unclaimed while, our entries strictly between them — then the
/// target is the element at the same offset inside the gap. Any disagreement (count mismatch, an
/// anchor in the wrong relative order, a claimed element inside the gap) refuses to match.
pub(in crate::tray) fn match_overflow_entry_by_anchors(
    matched: &[Option<&str>],
    named: &[bool],
    order: &[&str],
    target_id: &str,
    target_label_unknown: bool,
) -> Option<usize> {
    let target_pos = order.iter().position(|id| *id == target_id)?;
    let flyout_index_of = |id: &str| matched.iter().position(|m| *m == Some(id));
    // Nearest anchors around the target in OUR order.
    let (before_pos, before_flyout) = (0..target_pos)
        .rev()
        .find_map(|k| flyout_index_of(order[k]).map(|f| (k, f)))?;
    let (after_pos, after_flyout) = (target_pos + 1..order.len())
        .find_map(|k| flyout_index_of(order[k]).map(|f| (k, f)))?;
    if before_flyout >= after_flyout {
        return None; // Explorer's order disagrees with ours
    }
    for id in &order[before_pos + 1..after_pos] {
        if flyout_index_of(id).is_some() {
            return None; // an entry inside the gap is itself an anchor elsewhere
        }
    }
    if matched[before_flyout + 1..after_flyout].iter().any(Option::is_some) {
        return None; // a flyout element inside the gap is claimed by an entry outside it
    }
    let gap_entries = after_pos - before_pos - 1;
    let gap_icons = after_flyout - before_flyout - 1;
    if gap_entries == gap_icons && gap_entries != 0 {
        return Some(before_flyout + (target_pos - before_pos));
    }
    // Relaxed: Explorer's flyout order may disagree with ours (apps registered through our proxy
    // after the shell started, hidden icons, apps missing from our list), so the counts inside
    // the gap need not agree. When exactly ONE named, unclaimed element sits between the anchors
    // it can only be the target — which by definition has no usable label, or we would not be
    // here. Anything else (several named elements, none) still refuses.
    if !target_label_unknown {
        return None;
    }
    let named_in_gap: Vec<usize> = (before_flyout + 1..after_flyout)
        .filter(|&f| named[f])
        .collect();
    (named_in_gap.len() == 1).then(|| named_in_gap[0])
}

/// Performs the Explorer-faithful action on one `NotifyIconView` element and remembers its
/// CURRENT tooltip as the label of `(item.hwnd, item.uid)` for later clicks.
fn invoke_uia_tray_icon(icon: &UiaTrayIcon, item: &TrayIconEntry, kind: TrayClickKind) -> bool {
    if !icon.meta.raw_name.trim().is_empty() {
        if let Ok(mut map) = learned_overflow_tray_labels().write()
            && map.len() < 256
        {
            map.insert((item.hwnd, item.uid), icon.meta.raw_name.clone());
        }
        persist_tray_label(&item.exe_name, &icon.meta.raw_name);
    }
    invoke_tray_uia_element(&icon.el, kind)
}

/// Performs the Explorer-faithful UIA action for `kind` on a `NotifyIconView` element.
fn invoke_tray_uia_element(
    el: &windows::Win32::UI::Accessibility::IUIAutomationElement,
    kind: TrayClickKind,
) -> bool {
    match kind {
        TrayClickKind::LeftClick | TrayClickKind::DoubleClick => {
            if let Ok(pattern) = (unsafe {
                el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            }) && unsafe { pattern.Invoke() }.is_ok()
            {
                return true;
            }
            (unsafe {
                el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                    UIA_LegacyIAccessiblePatternId,
                )
            })
            .is_ok_and(|legacy| unsafe { legacy.DoDefaultAction() }.is_ok())
        }
        TrayClickKind::RightClick => {
            if let Ok(el3) = el.cast::<IUIAutomationElement3>()
                && unsafe { el3.ShowContextMenu() }.is_ok()
            {
                return true;
            }
            if let Ok(expand) = (unsafe {
                el.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                    UIA_ExpandCollapsePatternId,
                )
            }) && unsafe { expand.Expand() }.is_ok()
            {
                return true;
            }
            (unsafe {
                el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                    UIA_LegacyIAccessiblePatternId,
                )
            })
            .is_ok_and(|legacy| unsafe { legacy.DoDefaultAction() }.is_ok())
        }
    }
}

pub(in crate::tray) fn try_invoke_tray_icon_uia_in_hosts(
    item: &TrayIconEntry,
    kind: TrayClickKind,
    host_hwnds: &[HWND],
) -> bool {
    let exe_stem = uia_match_exe_stem(item.guid.as_deref(), &item.exe_name);

    if (item.tooltip.trim().is_empty() && exe_stem.is_empty() && item.guid.is_none())
        || host_hwnds.is_empty()
    {
        return false;
    }

    with_thread_tray_uia(|uia, true_cond| {
        for host in host_hwnds {
            let Ok(root) = (unsafe { uia.ElementFromHandle(*host) }) else {
                continue;
            };
            let Ok(elements) = (unsafe { root.FindAll(TreeScope_Descendants, true_cond) }) else {
                continue;
            };
            let count = unsafe { elements.Length() }.unwrap_or(0).min(1024);
            for idx in 0..count {
                let Ok(el) = (unsafe { elements.GetElement(idx) }) else {
                    continue;
                };
                let class_name = unsafe { el.CurrentClassName() }
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let auto_id = unsafe { el.CurrentAutomationId() }
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let raw_name = unsafe { el.CurrentName() }
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let class_lower = class_name.to_ascii_lowercase();
                let auto_lower = auto_id.to_ascii_lowercase();
                let name_lower = sanitize_tray_tooltip(&raw_name).to_lowercase();
                if !is_uia_tray_icon_element(&class_lower, &auto_lower, &name_lower) {
                    continue;
                }

                if !tray_uia_label_matches(
                    item.guid.as_deref(),
                    &item.tooltip,
                    exe_stem,
                    &auto_id,
                    &raw_name,
                ) {
                    continue;
                }

                match kind {
                    TrayClickKind::LeftClick => {
                        if let Ok(pattern) = unsafe {
                            el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(
                                UIA_InvokePatternId,
                            )
                        } && unsafe { pattern.Invoke() }.is_ok()
                        {
                            return true;
                        }
                        if let Ok(legacy) = unsafe {
                            el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                                UIA_LegacyIAccessiblePatternId,
                            )
                        } && unsafe { legacy.DoDefaultAction() }.is_ok()
                        {
                            return true;
                        }
                    }
                    TrayClickKind::RightClick => {
                        if let Ok(el3) = el.cast::<IUIAutomationElement3>()
                            && unsafe { el3.ShowContextMenu() }.is_ok()
                        {
                            return true;
                        }
                        if let Ok(expand) = unsafe {
                            el.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                                UIA_ExpandCollapsePatternId,
                            )
                        } && unsafe { expand.Expand() }.is_ok()
                        {
                            return true;
                        }
                        if let Ok(legacy) = unsafe {
                            el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                                UIA_LegacyIAccessiblePatternId,
                            )
                        } {
                            let default_action = unsafe { legacy.CurrentDefaultAction() }
                                .map(|b| b.to_string().to_lowercase())
                                .unwrap_or_default();
                            let is_context_action = default_action.contains("context")
                                || default_action.contains("menu")
                                || default_action.contains("上下文")
                                || default_action.contains("菜单");
                            if is_context_action && unsafe { legacy.DoDefaultAction() }.is_ok() {
                                return true;
                            }
                        }
                    }
                    TrayClickKind::DoubleClick => {}
                }
            }
        }
        false
    })
    .unwrap_or(false)
}

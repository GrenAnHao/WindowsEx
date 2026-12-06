use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::TreeScope_Descendants;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsWindow};
use windows::core::{PCWSTR, w};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;

use super::super::enumerate::sanitize_tray_tooltip;
use super::client::with_thread_tray_uia;
use super::matching::{is_uia_tray_icon_element, tray_uia_label_matches};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplorerUiaHostKind {
    PrimaryTaskbar,
    OverflowFlyout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tray) enum ExplorerUiaMatch {
    None,
    OverflowOnly,
    PrimaryTaskbar,
}

impl ExplorerUiaMatch {
    #[inline]
    pub(in crate::tray) fn is_matched(self) -> bool {
        self != Self::None
    }

    #[inline]
    pub(in crate::tray) fn is_primary_taskbar(self) -> bool {
        self == Self::PrimaryTaskbar
    }
}

fn collect_explorer_uia_hosts() -> Vec<(HWND, ExplorerUiaHostKind)> {
    let mut hosts = Vec::with_capacity(2);
    if let Some(tray) = find_explorer_primary_tray_hwnd()
        && unsafe { IsWindow(Some(tray)) }.as_bool()
    {
        hosts.push((tray, ExplorerUiaHostKind::PrimaryTaskbar));
    }
    if let Ok(overflow) =
        unsafe { FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null()) }
        && !overflow.0.is_null()
        && unsafe { IsWindow(Some(overflow)) }.as_bool()
    {
        hosts.push((overflow, ExplorerUiaHostKind::OverflowFlyout));
    }
    hosts
}

pub(super) fn collect_explorer_uia_host_hwnds() -> Vec<HWND> {
    collect_explorer_uia_hosts()
        .into_iter()
        .map(|(h, _)| h)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tray) struct ExplorerUiaTrayHint {
    pub(in crate::tray) auto_id_lower: String,
    pub(in crate::tray) name_lower: String,
    pub(in crate::tray) in_primary_tray: bool,
}

/// Collects live `NotifyIconView` entries from Explorer's taskbar and overflow XAML hosts
/// via UIAutomation, tagging whether each hint sits directly on `Shell_TrayWnd` (`in_primary_tray`)
/// or inside `TopLevelWindowForOverflowXamlIsland`, so pinned-outside and elevated/GUID icons
/// remain detectable even when `TaskbarCreated` is blocked by UIPI or `Shell_TrayWnd` is hidden.
pub(in crate::tray) fn query_explorer_live_uia_tray_hints() -> Vec<ExplorerUiaTrayHint> {
    let hosts = collect_explorer_uia_hosts();
    query_explorer_live_uia_tray_hints_in_typed_hosts(&hosts)
}

#[cfg(test)]
pub(in crate::tray) fn query_explorer_live_uia_tray_hints_in_hosts(
    host_hwnds: &[HWND],
) -> Vec<ExplorerUiaTrayHint> {
    let typed: Vec<(HWND, ExplorerUiaHostKind)> = host_hwnds
        .iter()
        .copied()
        .map(|h| (h, ExplorerUiaHostKind::PrimaryTaskbar))
        .collect();
    query_explorer_live_uia_tray_hints_in_typed_hosts(&typed)
}

fn query_explorer_live_uia_tray_hints_in_typed_hosts(
    hosts: &[(HWND, ExplorerUiaHostKind)],
) -> Vec<ExplorerUiaTrayHint> {
    if hosts.is_empty() {
        return Vec::new();
    }

    with_thread_tray_uia(|uia, true_cond| {
        let mut hints = Vec::new();
        for &(host, kind) in hosts {
            let Ok(root) = (unsafe { uia.ElementFromHandle(host) }) else {
                continue;
            };
            let Ok(elements) = (unsafe { root.FindAll(TreeScope_Descendants, true_cond) }) else {
                continue;
            };
            let cap = match kind {
                ExplorerUiaHostKind::PrimaryTaskbar => 1024,
                ExplorerUiaHostKind::OverflowFlyout => 512,
            };
            let count = unsafe { elements.Length() }.unwrap_or(0).min(cap);
            let in_primary_tray = kind == ExplorerUiaHostKind::PrimaryTaskbar;
            for idx in 0..count {
                let Ok(el) = (unsafe { elements.GetElement(idx) }) else {
                    continue;
                };
                let class_lower = unsafe { el.CurrentClassName() }
                    .map(|b| b.to_string().to_ascii_lowercase())
                    .unwrap_or_default();
                let auto_lower = unsafe { el.CurrentAutomationId() }
                    .map(|b| b.to_string().to_ascii_lowercase())
                    .unwrap_or_default();
                let name_lower = unsafe { el.CurrentName() }
                    .map(|b| sanitize_tray_tooltip(&b.to_string()).to_lowercase())
                    .unwrap_or_default();
                if !is_uia_tray_icon_element(&class_lower, &auto_lower, &name_lower) {
                    continue;
                }
                if auto_lower.is_empty() && name_lower.is_empty() {
                    continue;
                }
                hints.push(ExplorerUiaTrayHint {
                    auto_id_lower: auto_lower,
                    name_lower,
                    in_primary_tray,
                });
            }
        }
        hints
    })
    .unwrap_or_default()
}

pub(in crate::tray) fn match_explorer_uia_hint_status(
    guid: Option<&str>,
    tooltip: &str,
    exe_stem: &str,
    hints: &[ExplorerUiaTrayHint],
) -> ExplorerUiaMatch {
    if hints.is_empty() {
        return ExplorerUiaMatch::None;
    }
    let mut matched_overflow = false;
    for h in hints {
        if tray_uia_label_matches(
            guid,
            tooltip,
            exe_stem,
            &h.auto_id_lower,
            &h.name_lower,
        ) {
            if h.in_primary_tray {
                return ExplorerUiaMatch::PrimaryTaskbar;
            }
            matched_overflow = true;
        }
    }
    if matched_overflow {
        ExplorerUiaMatch::OverflowOnly
    } else {
        ExplorerUiaMatch::None
    }
}

pub(in crate::tray) fn matches_explorer_uia_hint(
    guid: Option<&str>,
    tooltip: &str,
    exe_stem: &str,
    hints: &[ExplorerUiaTrayHint],
) -> bool {
    match_explorer_uia_hint_status(guid, tooltip, exe_stem, hints).is_matched()
}

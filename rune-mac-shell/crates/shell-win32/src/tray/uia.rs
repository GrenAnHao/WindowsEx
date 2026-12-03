use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement3, IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, TreeScope_Descendants, UIA_ExpandCollapsePatternId, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, IsWindow, IsWindowVisible, SMTO_ABORTIFHUNG, SMTO_NORMAL, SendMessageTimeoutW, SetWindowLongPtrW, WM_COPYDATA};
use windows::core::{BOOL, GUID, Interface, PCWSTR, w};
use crate::ComGuard;
use crate::explorer_guard::find_explorer_primary_tray_hwnd;

use super::click::{tray_app_data_dir, tray_owner_thread_in_menu_mode, write_tray_app_data_file_atomic};
use super::enumerate::{build_explorer_rect_probe_payload, sanitize_tray_tooltip};
use super::popup_guard::{collect_tray_entry_tree_pids, enumerate_live_tray_popups_filtered};
use super::proxy::last_committed_tray_entries;
use super::types::{COPYDATA_TRAY_GET_RECT, ExplorerAllowlistedTrayGuid, TrayClickKind, TrayIconEntry, classify_explorer_allowlisted_guid, monotonic_ms_now, parse_guid_str};

fn fold_alnum_lower(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn primary_tooltip_head(s: &str) -> &str {
    let s = s.split('·').next().unwrap_or(s).trim();
    s.split(" - ").next().unwrap_or(s).trim()
}

#[inline]
pub(super) fn uia_match_exe_stem<'a>(guid_opt: Option<&str>, exe_path: &'a str) -> &'a str {
    if classify_explorer_allowlisted_guid(guid_opt).is_some() {
        return "";
    }
    Path::new(exe_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
}

#[inline]
pub(super) fn should_fallback_explorer_bluetooth_after_post(
    explorer_allowlisted: Option<ExplorerAllowlistedTrayGuid>,
    kind: TrayClickKind,
    reacted: bool,
) -> bool {
    explorer_allowlisted == Some(ExplorerAllowlistedTrayGuid::Bluetooth)
        && matches!(kind, TrayClickKind::LeftClick | TrayClickKind::DoubleClick)
        && !reacted
}

pub(crate) fn tray_uia_label_matches(
    guid_opt: Option<&str>,
    item_tooltip: &str,
    exe_stem: &str,
    el_auto_id: &str,
    el_raw_name: &str,
) -> bool {
    let guid_needle = guid_opt
        .unwrap_or("")
        .trim()
        .trim_matches(['{', '}'])
        .to_ascii_lowercase();
    let auto_lower = el_auto_id.trim().to_ascii_lowercase();
    if !guid_needle.is_empty() && auto_lower.contains(&guid_needle) {
        return true;
    }

    let clean_name = sanitize_tray_tooltip(el_raw_name).to_lowercase();
    if clean_name.is_empty() {
        return false;
    }

    let clean_tip = sanitize_tray_tooltip(item_tooltip).to_lowercase();
    if !clean_tip.is_empty() {
        if clean_name == clean_tip
            || clean_name.contains(&clean_tip)
            || clean_tip.contains(&clean_name)
        {
            return true;
        }
        let tip_head = primary_tooltip_head(&clean_tip);
        let name_head = primary_tooltip_head(&clean_name);
        if tip_head.chars().count() >= 2
            && name_head.chars().count() >= 2
            && (name_head == tip_head
                || name_head.contains(tip_head)
                || tip_head.contains(name_head))
        {
            return true;
        }
    }

    if classify_explorer_allowlisted_guid(guid_opt).is_some() {
        return false;
    }
    let stem_folded = fold_alnum_lower(exe_stem);
    let name_folded = fold_alnum_lower(&clean_name);
    stem_folded.chars().count() >= 4
        && !name_folded.is_empty()
        && (name_folded.contains(&stem_folded) || stem_folded.contains(&name_folded))
}

static TRAY_UIA_LIFECYCLE_LOCK: Mutex<()> = Mutex::new(());

/// Per-thread cached UIAutomation client, `TrueCondition`, and owning COM apartment guard.
///
/// Field drop order inside [`Drop`] is load-bearing: `cond` and `uia` MUST drop strictly before
/// `_com` (`CoUninitialize`) so STA/MTA COM proxies are never released on a torn-down apartment,
/// and creation/teardown are serialized via [`TRAY_UIA_LIFECYCLE_LOCK`] so concurrent process-MTA
/// `CoUninitialize` transitions on sibling threads cannot race `CUIAutomation` initialization.
struct CachedTrayUia {
    uia: Option<IUIAutomation>,
    cond: Option<IUIAutomationCondition>,
    _com: Option<ComGuard>,
}

impl CachedTrayUia {
    fn new() -> Option<Self> {
        let _serial = TRAY_UIA_LIFECYCLE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let com = ComGuard::init_sta_or_retain();
        for _attempt in 0..2 {
            let Ok(uia) = (unsafe {
                CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            }) else {
                continue;
            };
            if let Ok(cond) = unsafe { uia.CreateTrueCondition() } {
                return Some(Self {
                    uia: Some(uia),
                    cond: Some(cond),
                    _com: Some(com),
                });
            }
            drop(uia);
        }
        None
    }
}

impl Drop for CachedTrayUia {
    fn drop(&mut self) {
        if crate::is_process_shutting_down() {
            std::mem::forget(self.cond.take());
            std::mem::forget(self.uia.take());
            std::mem::forget(self._com.take());
            return;
        }
        let _serial = TRAY_UIA_LIFECYCLE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = self.cond.take();
        let _ = self.uia.take();
        let _ = self._com.take();
    }
}

thread_local! {
    static THREAD_TRAY_UIA: std::cell::RefCell<Option<std::rc::Rc<CachedTrayUia>>> =
        const { std::cell::RefCell::new(None) };
}

pub(super) fn with_thread_tray_uia<R>(
    f: impl FnOnce(&IUIAutomation, &IUIAutomationCondition) -> R,
) -> Option<R> {
    let cached = THREAD_TRAY_UIA
        .try_with(|cell| {
            let mut guard = cell.borrow_mut();
            if guard.is_none() {
                *guard = CachedTrayUia::new().map(std::rc::Rc::new);
            }
            guard.clone()
        })
        .ok()
        .flatten();
    let Some(cached) = cached else {
        // Never silent: a shell process that cannot create IUIAutomation would otherwise make
        // every Explorer-delivered click fail with no trace at all.
        let now_ms = monotonic_ms_now();
        let last = LAST_TRAY_UIA_UNAVAILABLE_WARN_MS.load(Ordering::Acquire);
        if last == 0 || now_ms.saturating_sub(last) > 5_000 {
            let _ = LAST_TRAY_UIA_UNAVAILABLE_WARN_MS.compare_exchange(
                last,
                now_ms,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            crate::logger::log_warn(format!(
                "tray UIA unavailable on thread {:?}: CoInitialize / CoCreateInstance(CUIAutomation) failed",
                thread::current().name()
            ));
        }
        return None;
    };
    let uia = cached.uia.as_ref()?;
    let cond = cached.cond.as_ref()?;
    Some(f(uia, cond))
}

static LAST_TRAY_UIA_UNAVAILABLE_WARN_MS: AtomicU64 = AtomicU64::new(0);

/// One-line state of the overflow flyout for diagnostics: visibility, XAML island host, and the
/// RAW element count of its UIA tree (or the UIA error), independent of icon filtering.
fn overflow_flyout_uia_diagnostics(overflow: HWND) -> String {
    let bridge = find_explorer_tray_content_bridge(overflow);
    let bridge_visible = bridge
        .map(|b| unsafe { GetWindowLongPtrW(b, GWL_STYLE) } as u32 & WS_VISIBLE.0 != 0);
    let mut raw = "uia=none".to_string();
    with_thread_tray_uia(|uia, cond| {
        raw = match unsafe { uia.ElementFromHandle(overflow) } {
            Err(e) => format!("ElementFromHandle err {e}"),
            Ok(root) => match unsafe { root.FindAll(TreeScope_Descendants, cond) } {
                Err(e) => format!("FindAll err {e}"),
                Ok(els) => format!("raw={}", unsafe { els.Length() }.unwrap_or(0)),
            },
        };
    });
    let taskbar = find_explorer_primary_tray_hwnd().unwrap_or_default();
    format!(
        "hwnd=0x{:x} visible={} ex=0x{:x} bridge_visible={bridge_visible:?} {raw} taskbar_visible={} fg=0x{:x}",
        overflow.0 as isize,
        unsafe { IsWindowVisible(overflow) }.as_bool(),
        unsafe { GetWindowLongPtrW(overflow, GWL_EXSTYLE) },
        unsafe { IsWindowVisible(taskbar) }.as_bool(),
        unsafe { GetForegroundWindow() }.0 as isize
    )
}

/// Explicitly drops the calling thread's cached `IUIAutomation` + `TrueCondition` + owning
/// `ComGuard` before an enclosing `OleUninitialize()` / `CoUninitialize()` or short-lived worker
/// thread exit.
pub fn release_thread_tray_uia() {
    let _ = THREAD_TRAY_UIA.try_with(|cell| {
        let _ = cell.borrow_mut().take();
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplorerUiaHostKind {
    PrimaryTaskbar,
    OverflowFlyout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExplorerUiaMatch {
    None,
    OverflowOnly,
    PrimaryTaskbar,
}

impl ExplorerUiaMatch {
    #[inline]
    pub(super) fn is_matched(self) -> bool {
        self != Self::None
    }

    #[inline]
    pub(super) fn is_primary_taskbar(self) -> bool {
        self == Self::PrimaryTaskbar
    }
}

/// Pure classifier identifying third-party system tray icon elements inside Windows 11's
/// `Shell_TrayWnd` / `TopLevelWindowForOverflowXamlIsland` XAML UIA trees while rejecting
/// built-in taskbar chrome (chevron, clock, quick settings, input indicator, widgets, etc.).
pub(super) fn is_uia_tray_icon_element(class_lower: &str, auto_lower: &str, name_lower: &str) -> bool {
    let is_system_chrome = |s: &str| {
        s.contains("chevron")
            || s.contains("clock")
            || s.contains("showdesktop")
            || s.contains("inputindicator")
            || s.contains("actioncenter")
            || s.contains("notificationcenter")
            || s.contains("controlcenter")
            || s.contains("touchkeyboard")
            || s.contains("virtualtouchpad")
            || s.contains("penmenu")
            || s.contains("copilot")
            || s.contains("omnibox")
            || s.contains("taskview")
            || s.contains("startbutton")
            || s.contains("searchbutton")
            || s.contains("widget")
            || s.contains("systemtray.notification")
            || s.contains("systemtray.accentbutton")
    };
    if is_system_chrome(class_lower) || is_system_chrome(auto_lower) {
        return false;
    }
    if class_lower.contains("notifyicon") || auto_lower.contains("notifyitem") {
        return true;
    }
    class_lower == "systemtray.normalbutton"
        && !auto_lower.starts_with("systemtrayicon")
        && !name_lower.is_empty()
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

fn collect_explorer_uia_host_hwnds() -> Vec<HWND> {
    collect_explorer_uia_hosts()
        .into_iter()
        .map(|(h, _)| h)
        .collect()
}

/// Attempts to invoke a live Windows 11 `NotifyIconView` XAML element via UIAutomation
/// (`Shell_TrayWnd` and `TopLevelWindowForOverflowXamlIsland`, even when hidden via `SW_HIDE`).
///
/// Note: `explorer.exe` hosts these XAML islands with shell privileges that bypass cross-process
/// UIPI restrictions when invoking elevated (`High IL`) tray applications and knows every
/// application's exact registered `uCallbackMessage` and `uVersion`.
pub(super) fn try_invoke_tray_icon_uia(item: &TrayIconEntry, kind: TrayClickKind) -> bool {
    let host_hwnds = collect_explorer_uia_host_hwnds();
    if try_invoke_tray_icon_uia_in_hosts(item, kind, &host_hwnds) {
        return true;
    }
    // Overflow icons: the flyout's XAML island unloads its UIA tree while collapsed, so the
    // element only exists after opening the flyout (transparently).
    try_invoke_tray_icon_uia_via_overflow(item, kind)
}

/// Poll interval while waiting for the overflow flyout's XAML tree to populate.
pub(super) const TRAY_UIA_OVERFLOW_POLL_MS: u64 = 40;
/// Tight poll right after presenting the flyout, so its UIA tree is picked up as soon as the
/// island loads.
pub(super) const TRAY_UIA_OVERFLOW_FAST_POLL_MS: u64 = 5;
/// Upper bound for the overflow flyout to expose its `NotifyIconView` elements.
pub(super) const TRAY_UIA_OVERFLOW_WAIT_MS: u64 = 1_400;
/// Upper bound for Explorer's XAML islands to (re)load their UIA trees after being presented.
pub(super) const TRAY_UIA_XAML_READY_WAIT_MS: u64 = 1_200;

/// Explorer-delivered click for an icon whose registration we never observed.
///
/// Explorer knows every icon's exact `uCallbackMessage` / `uVersion` and holds the shell
/// privileges to reach elevated apps, so letting IT deliver the click is the only correct path
/// for an app that ignores `TaskbarCreated` (Delphi / VCL tray agents such as `xgTrayIcon.exe`).
/// The icon lives in the NotifyIcon overflow flyout, whose XAML island exposes a UIA tree only
/// while its window AND its island host child are visible. Under the shell Explorer's taskbar is
/// in `ABS_AUTOHIDE` and hidden, so the sequence is: borrow the keep-hidden guard
/// ([`crate::explorer_guard::with_native_tray_borrow`]), present Explorer's taskbar, the flyout
/// window and both island hosts **rendered fully transparent** (`WS_EX_LAYERED`, alpha 0 —
/// invisible to the user), locate the element, perform the Explorer-faithful UIA action, and hide
/// everything again. The flyout window is hidden (NOT collapsed: collapsing the XAML flyout while
/// the application's fresh menu is still appearing cancels it).
fn try_invoke_tray_icon_uia_via_overflow(item: &TrayIconEntry, kind: TrayClickKind) -> bool {
    let exe_stem = uia_match_exe_stem(item.guid.as_deref(), &item.exe_name);
    if item.tooltip.trim().is_empty() && exe_stem.is_empty() && item.guid.is_none() {
        return false;
    }
    let ident_guid = item
        .guid
        .as_deref()
        .and_then(parse_guid_str)
        .unwrap_or_default();
    // `(delivered, opened_by_explorer)`
    let run = || -> (bool, bool) {
        let started = Instant::now();
        let Some(mut ctx) = NativeTrayShow::enter() else {
            crate::logger::log_info(format!(
                "tray click id={} kind={kind:?} explorer-delivered overflow: no Explorer taskbar",
                item.id
            ));
            return (false, false);
        };
        let known_entries: Vec<TrayIconEntry> = last_committed_tray_entries()
            .read()
            .map(|snapshot| snapshot.clone())
            .unwrap_or_default();
        let Some((overflow_hwnd, opened_by_explorer)) = ctx.open_overflow_flyout() else {
            crate::logger::log_info(format!(
                "tray click id={} kind={kind:?} explorer-delivered overflow: flyout unavailable ({} ms, taskbar was visible={})",
                item.id,
                started.elapsed().as_millis(),
                ctx.primary_was_visible
            ));
            return (false, false);
        };
        load_persisted_tray_labels_once();
        let learned_label = learned_overflow_tray_labels()
            .read()
            .ok()
            .and_then(|map| map.get(&(item.hwnd, item.uid)).cloned())
            .or_else(|| {
                let key = normalized_exe_label_key(&item.exe_name);
                learned_tray_labels_by_exe()
                    .read()
                    .ok()
                    .and_then(|map| map.get(&key).cloned())
            });
        let mut expected_rect: Option<RECT> = None;
        let mut invoked = false;
        let mut icons_seen = 0usize;
        let mut unmatched = 0usize;
        let mut fast_polls = 0u32;
        let mut last_diagnostics = String::new();
        let mut diagnostic_polls = 0u32;
        while !invoked && started.elapsed() < Duration::from_millis(TRAY_UIA_OVERFLOW_WAIT_MS) {
            if expected_rect.is_none()
                && let Some(rc) = explorer_tray_icon_rect_direct(item.hwnd, item.uid, ident_guid)
            {
                expected_rect = Some(rc);
            }
            let icons = collect_overflow_tray_icons(ctx.overflow_hwnd().unwrap_or_default());
            icons_seen = icons.len();
            if icons.is_empty() && diagnostic_polls < 4 {
                diagnostic_polls += 1;
                last_diagnostics = overflow_flyout_uia_diagnostics(overflow_hwnd);
                thread::sleep(Duration::from_millis(60));
            }
            let (selected, unmatched_count) = select_overflow_tray_icon_index(
                &icons,
                item,
                exe_stem,
                expected_rect,
                learned_label.as_deref(),
                &known_entries,
            );
            unmatched = unmatched_count;
            if let Some(index) = selected {
                // Exactly one Explorer-faithful action per click — never a retry burst.
                invoked = invoke_overflow_tray_icon(&icons[index], item, kind);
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

/// Upper bound (ms) for the deferred overflow-flyout collapse to wait for the application's
/// menu / popup to disappear before collapsing it.
const TRAY_UIA_OVERFLOW_COLLAPSE_WAIT_MS: u64 = 120_000;

/// Collapses an overflow flyout that EXPLORER opened once the application's menu / popup it
/// produced is gone (collapsing earlier cancels that menu). Idempotent: at most one waiter is
/// alive at a time.
fn schedule_overflow_flyout_collapse(item: &TrayIconEntry) {
    static COLLAPSE_PENDING: AtomicBool = AtomicBool::new(false);
    if COLLAPSE_PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let tree_pids = collect_tray_entry_tree_pids(item);
    let owner = item.hwnd;
    let _ = thread::Builder::new()
        .name("shell-win32-tray-overflow-collapse".into())
        .spawn(move || {
            let started = Instant::now();
            while started.elapsed() < Duration::from_millis(TRAY_UIA_OVERFLOW_COLLAPSE_WAIT_MS) {
                thread::sleep(Duration::from_millis(150));
                let popups = enumerate_live_tray_popups_filtered(&tree_pids, true, None);
                if popups.is_empty() && !tray_owner_thread_in_menu_mode(owner) {
                    break;
                }
            }
            collapse_overflow_flyout_now();
            COLLAPSE_PENDING.store(false, Ordering::Release);
        });
}

/// Collapses an Explorer-opened overflow flyout now (no-op when it is already collapsed or
/// Explorer is gone).
fn collapse_overflow_flyout_now() {
    let run = || {
        let started = Instant::now();
        let Some(mut ctx) = NativeTrayShow::enter() else {
            return;
        };
        let collapsed = ctx.overflow_flyout_toggle_or_wait(false, TRAY_UIA_XAML_READY_WAIT_MS);
        crate::logger::log_info(format!(
            "tray overflow flyout collapse -> {collapsed} ({} ms)",
            started.elapsed().as_millis()
        ));
    };
    if crate::explorer_guard::are_shell_taskbars_hidden() {
        crate::explorer_guard::with_native_tray_borrow(run);
    } else {
        run();
    }
}

use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::UI::Accessibility::{
    ExpandCollapseState_Expanded, IUIAutomationElement, IUIAutomationTogglePattern, ToggleState_On,
    UIA_TogglePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    LWA_ALPHA, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes, ShowWindow, WS_EX_LAYERED, WS_VISIBLE,
};

/// RAII "transparent native tray show". Presents Explorer's taskbar, the NotifyIcon overflow
/// flyout and both XAML island hosts fully transparent (alpha-0 layered) so their UIA trees load,
/// and on drop restores every style, hides the flyout again and hides the taskbar again if it was
/// hidden before (alpha reset to opaque first, so Explorer's layered state never leaks an alpha-0
/// taskbar into a later restoration).
struct NativeTrayShow {
    primary: HWND,
    primary_ex_style: isize,
    primary_was_visible: bool,
    /// Island host children we showed ourselves (hidden again on drop).
    content_bridge_shown: Option<HWND>,
    overflow_bridge_shown: Option<HWND>,
}

impl NativeTrayShow {
    fn enter() -> Option<Self> {
        let primary = find_explorer_primary_tray_hwnd()?;
        let primary_ex_style = unsafe { GetWindowLongPtrW(primary, GWL_EXSTYLE) };
        let primary_was_visible = unsafe { IsWindowVisible(primary) }.as_bool();
        let mut ctx = Self {
            primary,
            primary_ex_style,
            primary_was_visible,
            content_bridge_shown: None,
            overflow_bridge_shown: None,
        };
        if !primary_was_visible {
            ctx.make_transparent(primary);
            unsafe {
                let _ = ShowWindow(primary, SW_SHOWNOACTIVATE);
                // Re-apply: Explorer may reset the layered attributes while showing the taskbar.
                let _ = SetLayeredWindowAttributes(primary, COLORREF(0), 0, LWA_ALPHA);
            }
        }
        ctx.show_content_bridge_if_hidden();
        Some(ctx)
    }

    fn make_transparent(&self, hwnd: HWND) {
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        }
    }

    fn overflow_hwnd(&self) -> Option<HWND> {
        let h = unsafe { FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null()) }
            .unwrap_or_default();
        (!h.0.is_null() && unsafe { IsWindow(Some(h)) }.as_bool()).then_some(h)
    }

    /// Shows the XAML island host child of `host` unless it is already visible; returns the child
    /// only when WE showed it (so the caller can hide it again).
    ///
    /// In the shell's steady state Explorer's taskbar is in `ABS_AUTOHIDE`: it sits off-screen and
    /// keeps the island host (`Windows.UI.Composition.DesktopWindowContentBridge`) hidden, so even
    /// a shown `Shell_TrayWnd` exposes only two legacy Win32 children and NOT a single
    /// `SystemTray.*` element. Showing that child — inside an alpha-0 parent, i.e. invisible —
    /// makes Explorer reload the island's UIA tree immediately (verified live: 31 elements incl.
    /// the chevron, 16 `NotifyItemIcon`s in the flyout, both at t+0 ms). Explorer re-hides the
    /// taskbar's host asynchronously while processing the taskbar's own `WM_SHOWWINDOW`, so every
    /// retry re-asserts it.
    fn show_bridge_unless_visible(host: HWND) -> Option<HWND> {
        let bridge = find_explorer_tray_content_bridge(host)?;
        unsafe {
            if GetWindowLongPtrW(bridge, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 {
                return None;
            }
            let _ = ShowWindow(bridge, SW_SHOWNOACTIVATE);
            (GetWindowLongPtrW(bridge, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0).then_some(bridge)
        }
    }

    fn show_content_bridge_if_hidden(&mut self) {
        if let Some(bridge) = Self::show_bridge_unless_visible(self.primary) {
            self.content_bridge_shown = Some(bridge);
        }
    }

    /// Presents the overflow flyout invisibly: alpha-0 show of its window and of the island host
    /// child that carries the icon list.
    fn present_overflow_flyout(&mut self, overflow: HWND) {
        self.make_transparent(overflow);
        let was_visible = unsafe { IsWindowVisible(overflow) }.as_bool();
        let shown = unsafe { ShowWindow(overflow, SW_SHOWNOACTIVATE) }.as_bool();
        let now_visible = unsafe { IsWindowVisible(overflow) }.as_bool();
        if let Some(bridge) = Self::show_bridge_unless_visible(overflow) {
            self.overflow_bridge_shown = Some(bridge);
        }
        let after_bridge_visible = unsafe { IsWindowVisible(overflow) }.as_bool();
        crate::logger::log_info(format!(
            "tray overflow flyout presented: hwnd=0x{:x} was_visible={was_visible} show_window_prev={shown} visible_after_show={now_visible} visible_after_bridge={after_bridge_visible} taskbar_visible={} fg=0x{:x}",
            overflow.0 as isize,
            unsafe { IsWindowVisible(self.primary) }.as_bool(),
            unsafe { GetForegroundWindow() }.0 as isize
        ));
    }

    /// Makes the overflow flyout's icon list reachable. Returns `(overflow, opened_by_explorer)`.
    /// An existing flyout window (Explorer keeps it across collapses) is simply presented; only a
    /// never-created one needs Explorer's chevron to open it first.
    fn open_overflow_flyout(&mut self) -> Option<(HWND, bool)> {
        if let Some(overflow) = self.overflow_hwnd() {
            self.present_overflow_flyout(overflow);
            return Some((overflow, false));
        }
        if !self.overflow_flyout_toggle_or_wait(true, TRAY_UIA_XAML_READY_WAIT_MS) {
            return None;
        }
        let started = Instant::now();
        loop {
            if let Some(overflow) = self.overflow_hwnd() {
                self.present_overflow_flyout(overflow);
                return Some((overflow, true));
            }
            if started.elapsed() >= Duration::from_millis(600) {
                return None;
            }
            thread::sleep(Duration::from_millis(TRAY_UIA_OVERFLOW_FAST_POLL_MS));
        }
    }

    /// Hides the flyout window (and the island host we showed) without touching Explorer's
    /// logical flyout state.
    fn hide_overflow_flyout(&mut self) {
        if let Some(overflow) = self.overflow_hwnd() {
            crate::logger::log_info(format!(
                "tray overflow flyout hide requested: hwnd=0x{:x} visible_before={}",
                overflow.0 as isize,
                unsafe { IsWindowVisible(overflow) }.as_bool()
            ));
            unsafe {
                let _ = ShowWindow(overflow, SW_HIDE);
            }
        }
        if let Some(bridge) = self.overflow_bridge_shown.take()
            && unsafe { IsWindow(Some(bridge)) }.as_bool()
        {
            unsafe {
                let _ = ShowWindow(bridge, SW_HIDE);
            }
        }
    }

    /// Toggles the "show hidden icons" chevron. `open == true` expands the flyout; `open == false`
    /// collapses it when it is expanded. Returns `false` while the taskbar's XAML island has not
    /// (re)loaded its UIA tree yet or the action did not succeed — the caller bounds the retries.
    fn overflow_flyout_toggle(&mut self, open: bool) -> bool {
        self.show_content_bridge_if_hidden();
        let mut did = false;
        with_thread_tray_uia(|uia, cond| {
            let Ok(root) = (unsafe { uia.ElementFromHandle(self.primary) }) else {
                return;
            };
            let Ok(els) = (unsafe { root.FindAll(TreeScope_Descendants, cond) }) else {
                return;
            };
            let n = unsafe { els.Length() }.unwrap_or(0).min(1024);
            for i in 0..n {
                let Ok(el) = (unsafe { els.GetElement(i) }) else {
                    continue;
                };
                let cls = unsafe { el.CurrentClassName() }
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let name = unsafe { el.CurrentName() }
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let name_lower = name.to_ascii_lowercase();
                if cls != "SystemTray.NormalButton"
                    || !(name_lower.contains("hidden") || name.contains("隐藏"))
                {
                    continue;
                }
                let expand = unsafe {
                    el.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                        UIA_ExpandCollapsePatternId,
                    )
                }
                .ok();
                let expand_state = expand
                    .as_ref()
                    .and_then(|x| unsafe { x.CurrentExpandCollapseState() }.ok());
                let toggle = unsafe {
                    el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                }
                .ok();
                let toggle_state = toggle
                    .as_ref()
                    .and_then(|t| unsafe { t.CurrentToggleState() }.ok());
                let flyout_is_open =
                    expand_state == Some(ExpandCollapseState_Expanded) || toggle_state == Some(ToggleState_On);
                if open {
                    if let Some(x) = expand.as_ref().filter(|_| !flyout_is_open) {
                        did = unsafe { x.Expand() }.is_ok();
                    }
                    if !did
                        && let Some(t) = toggle.as_ref().filter(|_| !flyout_is_open)
                    {
                        did = unsafe { t.Toggle() }.is_ok();
                    }
                    if !did
                        && let Ok(p) = unsafe {
                            el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                        }
                    {
                        did = unsafe { p.Invoke() }.is_ok();
                    }
                } else if let Some(x) = expand.as_ref() {
                    did = if expand_state == Some(ExpandCollapseState_Expanded) {
                        unsafe { x.Collapse() }.is_ok()
                    } else {
                        true // already collapsed
                    };
                } else if let Some(t) = toggle.as_ref() {
                    did = if toggle_state == Some(ToggleState_On) {
                        unsafe { t.Toggle() }.is_ok()
                    } else {
                        true
                    };
                } else {
                    // Plain Invoke TOGGLES the flyout, so it may only close a flyout that is
                    // visibly open — otherwise it would open one.
                    let overflow_visible = self
                        .overflow_hwnd()
                        .is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool());
                    if overflow_visible
                        && let Ok(p) = unsafe {
                            el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                        }
                    {
                        did = unsafe { p.Invoke() }.is_ok();
                    } else {
                        did = true;
                    }
                }
                break;
            }
        });
        did
    }

    /// Retries [`Self::overflow_flyout_toggle`] while Explorer's XAML island is still loading.
    fn overflow_flyout_toggle_or_wait(&mut self, open: bool, max_wait_ms: u64) -> bool {
        let started = Instant::now();
        loop {
            if self.overflow_flyout_toggle(open) {
                return true;
            }
            if started.elapsed() >= Duration::from_millis(max_wait_ms) {
                return false;
            }
            thread::sleep(Duration::from_millis(TRAY_UIA_OVERFLOW_POLL_MS));
        }
    }
}

impl Drop for NativeTrayShow {
    fn drop(&mut self) {
        self.hide_overflow_flyout();
        unsafe {
            if let Some(overflow) = self.overflow_hwnd() {
                let _ = SetLayeredWindowAttributes(overflow, COLORREF(0), 255, LWA_ALPHA);
            }
            // Always reset the alpha first so Explorer's layered state never keeps an
            // alpha-0 taskbar after a later restoration (`SW_SHOW` alone would stay invisible).
            let _ = SetLayeredWindowAttributes(self.primary, COLORREF(0), 255, LWA_ALPHA);
            if !self.primary_was_visible {
                let _ = ShowWindow(self.primary, SW_HIDE);
            }
            if let Some(bridge) = self.content_bridge_shown.take()
                && IsWindow(Some(bridge)).as_bool()
            {
                let _ = ShowWindow(bridge, SW_HIDE);
            }
            SetWindowLongPtrW(self.primary, GWL_EXSTYLE, self.primary_ex_style);
        }
    }
}

/// Explorer's XAML island host child of a `Shell_TrayWnd` / overflow flyout window
/// (`Windows.UI.Composition.DesktopWindowContentBridge`).
pub(super) fn find_explorer_tray_content_bridge(host: HWND) -> Option<HWND> {
    unsafe extern "system" fn enum_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(lparam.0 as *mut Option<HWND>);
            let mut class_buf = [0u16; 80];
            let len = GetClassNameW(hwnd, &mut class_buf);
            if utf16_eq(
                &class_buf[..len as usize],
                "Windows.UI.Composition.DesktopWindowContentBridge",
            ) {
                *out = Some(hwnd);
                return BOOL(0);
            }
            BOOL(1)
        }
    }
    let mut found: Option<HWND> = None;
    unsafe {
        let _ = EnumChildWindows(
            Some(host),
            Some(enum_child),
            LPARAM(&mut found as *mut Option<HWND> as isize),
        );
    }
    found
}

#[inline]
fn utf16_eq(units: &[u16], ascii: &str) -> bool {
    units.len() == ascii.len()
        && units
            .iter()
            .zip(ascii.bytes())
            .all(|(&u, b)| u == u16::from(b))
}

/// One `shell32!Shell_NotifyIconGetRect` `WM_COPYDATA(dwData = 3)` round trip sent DIRECTLY to
/// Explorer's real `Shell_TrayWnd` (`msg`: `2` = size, `1` = position). Returns
/// `(sent, LRESULT)`.
pub(super) fn send_explorer_rect_probe(
    explorer_hwnd: HWND,
    hwnd: isize,
    uid: u32,
    guid: GUID,
    msg: u32,
) -> (bool, usize) {
    let (wparam, mut buf) = build_explorer_rect_probe_payload(hwnd, uid, guid, msg);
    let cds = COPYDATASTRUCT {
        dwData: COPYDATA_TRAY_GET_RECT,
        cbData: buf.len() as u32,
        lpData: buf.as_mut_ptr() as *mut c_void,
    };
    let mut res: usize = 0;
    let sent = unsafe {
        SendMessageTimeoutW(
            explorer_hwnd,
            WM_COPYDATA,
            wparam,
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG | SMTO_NORMAL,
            40,
            Some(&mut res),
        )
    };
    (sent.0 != 0, res)
}

/// Explorer's own answer for one icon's current screen rect, asked directly of Explorer's real
/// `Shell_TrayWnd` — never through `Shell_NotifyIconGetRect`, which in our process resolves to our
/// own top-most proxy and mirrors MenuBar rects instead. `Some` only while Explorer actually
/// renders the icon (for a collapsed icon: with the overflow flyout open by Explorer itself).
fn explorer_tray_icon_rect_direct(hwnd: isize, uid: u32, guid: GUID) -> Option<RECT> {
    let explorer_hwnd = find_explorer_primary_tray_hwnd()?;
    let (size_ok, size_res) = send_explorer_rect_probe(explorer_hwnd, hwnd, uid, guid, 2);
    let (pos_ok, pos_res) = send_explorer_rect_probe(explorer_hwnd, hwnd, uid, guid, 1);
    decode_explorer_rect_lresults(size_ok, size_res, pos_ok, pos_res)
}

/// Decodes Explorer's two `Shell_NotifyIconGetRect` LRESULT answers (`2` = size, `1` = position,
/// each `LOWORD | HIWORD << 16`) into a screen rect. `None` for every "not registered / collapsed
/// in overflow" answer (`0`, `-1`, `0xFFFFFFFF`) or an empty size.
#[inline]
pub(super) fn decode_explorer_rect_lresults(
    size_ok: bool,
    size_res: usize,
    pos_ok: bool,
    pos_res: usize,
) -> Option<RECT> {
    let not_registered =
        |ok: bool, res: usize| !ok || res == 0 || res == u32::MAX as usize || (res as isize) == -1;
    if not_registered(size_ok, size_res) {
        return None;
    }
    let width = (size_res & 0xFFFF) as u16 as i16;
    let height = ((size_res >> 16) & 0xFFFF) as u16 as i16;
    if width <= 0 || height <= 0 {
        return None;
    }
    if not_registered(pos_ok, pos_res) {
        return None;
    }
    let x = (pos_res & 0xFFFF) as u16 as i16 as i32;
    let y = ((pos_res >> 16) & 0xFFFF) as u16 as i16 as i32;
    Some(RECT {
        left: x,
        top: y,
        right: x + width as i32,
        bottom: y + height as i32,
    })
}

/// Center-distance tolerant rect match: Explorer reports the icon's glyph rect while the UIA
/// element bounds cover the whole `NotifyIconView` button, so exact equality never holds.
#[inline]
pub(super) fn tray_uia_rect_matches(expected: RECT, actual: RECT) -> bool {
    let expected_cx = (expected.left + expected.right) / 2;
    let expected_cy = (expected.top + expected.bottom) / 2;
    let actual_cx = (actual.left + actual.right) / 2;
    let actual_cy = (actual.top + actual.bottom) / 2;
    let tolerance = ((expected.right - expected.left)
        .max(expected.bottom - expected.top)
        / 2)
        .max(8);
    (expected_cx - actual_cx).abs() <= tolerance && (expected_cy - actual_cy).abs() <= tolerance
}

/// Explorer's CURRENT tooltip per `(hwnd, uid)`, learned from the flyout element that matched an
/// icon by Explorer's rect or by order. Registry rows only know `InitialTooltip` / the executable
/// name, so later clicks can match by this label directly.
pub(super) fn learned_overflow_tray_labels() -> &'static RwLock<HashMap<(isize, u32), String>> {
    static TABLE: OnceLock<RwLock<HashMap<(isize, u32), String>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(super) static LAST_MODIFY_LABEL_LEARN_MS: AtomicU64 = AtomicU64::new(0);

/// Persisted `executable -> Explorer tooltip` pairs so a registry-only icon (whose tooltip we
/// never saw) is matched by its learned label from the very first click after a shell restart.
/// File: `%APPDATA%\rune-mac-shell\tray_labels.txt`, one `<exe>\t<label>` per line.
pub(super) fn learned_tray_labels_by_exe() -> &'static RwLock<HashMap<String, String>> {
    static TABLE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn tray_labels_file_path() -> Option<PathBuf> {
    tray_app_data_dir().map(|dir| dir.join("tray_labels.txt"))
}

#[inline]
pub(super) fn normalized_exe_label_key(exe: &str) -> String {
    exe.trim().to_ascii_lowercase()
}

pub(super) fn unescape_tray_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

pub(super) fn escape_tray_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for ch in label.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

pub(super) static TRAY_LABELS_LOADED: AtomicBool = AtomicBool::new(false);

fn load_persisted_tray_labels_once() {
    if TRAY_LABELS_LOADED.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(path) = tray_labels_file_path() else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    if let Ok(mut map) = learned_tray_labels_by_exe().write() {
        for line in text.lines() {
            let Some((exe, label)) = line.split_once('\t') else {
                continue;
            };
            let label = unescape_tray_label(label);
            if !exe.is_empty() && !label.trim().is_empty() {
                map.insert(exe.to_string(), label);
            }
        }
    }
}

/// Remembers `label` as the tooltip Explorer shows for `exe`'s tray icon and (when it changed)
/// rewrites the whole file off the click path.
pub(super) fn persist_tray_label(exe: &str, label: &str) {
    let key = normalized_exe_label_key(exe);
    if key.is_empty() || label.trim().is_empty() {
        return;
    }
    load_persisted_tray_labels_once();
    let snapshot: Vec<(String, String)> = {
        let Ok(mut map) = learned_tray_labels_by_exe().write() else {
            return;
        };
        if map.get(&key).is_some_and(|known| known == label) {
            return;
        }
        if map.len() >= 256 {
            map.clear();
        }
        map.insert(key, label.to_string());
        map.iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    let mut text = String::new();
    for (exe, label) in snapshot {
        text.push_str(&exe);
        text.push('\t');
        text.push_str(&escape_tray_label(&label));
        text.push('\n');
    }
    write_tray_app_data_file_atomic("tray_labels.txt", text);
}

/// One `NotifyIconView` element of the overflow flyout, in Explorer's display order.
struct OverflowTrayIcon {
    el: IUIAutomationElement,
    auto_id: String,
    raw_name: String,
    rect: Option<RECT>,
}

fn collect_overflow_tray_icons(overflow: HWND) -> Vec<OverflowTrayIcon> {
    let mut icons: Vec<OverflowTrayIcon> = Vec::new();
    if overflow.0.is_null() {
        return icons;
    }
    with_thread_tray_uia(|uia, cond| {
        let Ok(root) = (unsafe { uia.ElementFromHandle(overflow) }) else {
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
            icons.push(OverflowTrayIcon {
                el,
                auto_id,
                raw_name,
                rect,
            });
        }
    });
    icons
}

/// Pure selection of the flyout element for `item`; returns `(index, unmatched_element_count)`.
///
/// Priority: Explorer's own rect → the item's label (tooltip / executable stem / learned label)
/// → order matching between label anchors ([`match_overflow_entry_by_anchors`]). Never guesses.
fn select_overflow_tray_icon_index(
    icons: &[OverflowTrayIcon],
    item: &TrayIconEntry,
    exe_stem: &str,
    expected_rect: Option<RECT>,
    learned_label: Option<&str>,
    known_entries: &[TrayIconEntry],
) -> (Option<usize>, usize) {
    if let Some(rc) = expected_rect
        && let Some(index) = icons
            .iter()
            .position(|icon| icon.rect.is_some_and(|r| tray_uia_rect_matches(rc, r)))
    {
        return (Some(index), 0);
    }
    let learned_label = learned_label.map(sanitize_tray_tooltip);
    if let Some(index) = icons.iter().position(|icon| {
        tray_uia_label_matches(
            item.guid.as_deref(),
            &item.tooltip,
            exe_stem,
            &icon.auto_id,
            &icon.raw_name,
        ) || learned_label
            .as_deref()
            .is_some_and(|l| !l.is_empty() && *l == sanitize_tray_tooltip(&icon.raw_name))
    }) {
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
                        &icon.auto_id,
                        &icon.raw_name,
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
        .map(|icon| !sanitize_tray_tooltip(&icon.raw_name).trim().is_empty())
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
            .map(|(icon, m)| format!("{:?}->{}", icon.raw_name, m.unwrap_or("-")))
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
pub(super) fn match_overflow_entry_by_anchors(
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

/// Performs the Explorer-faithful action on one flyout element and remembers its CURRENT tooltip
/// as the label of `(item.hwnd, item.uid)` for later clicks.
fn invoke_overflow_tray_icon(icon: &OverflowTrayIcon, item: &TrayIconEntry, kind: TrayClickKind) -> bool {
    if !icon.raw_name.trim().is_empty() {
        if let Ok(mut map) = learned_overflow_tray_labels().write()
            && map.len() < 256
        {
            map.insert((item.hwnd, item.uid), icon.raw_name.clone());
        }
        persist_tray_label(&item.exe_name, &icon.raw_name);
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

pub(super) fn try_invoke_tray_icon_uia_in_hosts(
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExplorerUiaTrayHint {
    pub(super) auto_id_lower: String,
    pub(super) name_lower: String,
    pub(super) in_primary_tray: bool,
}

/// Collects live `NotifyIconView` entries from Explorer's taskbar and overflow XAML hosts
/// via UIAutomation, tagging whether each hint sits directly on `Shell_TrayWnd` (`in_primary_tray`)
/// or inside `TopLevelWindowForOverflowXamlIsland`, so pinned-outside and elevated/GUID icons
/// remain detectable even when `TaskbarCreated` is blocked by UIPI or `Shell_TrayWnd` is hidden.
pub(super) fn query_explorer_live_uia_tray_hints() -> Vec<ExplorerUiaTrayHint> {
    let hosts = collect_explorer_uia_hosts();
    query_explorer_live_uia_tray_hints_in_typed_hosts(&hosts)
}

#[cfg(test)]
pub(super) fn query_explorer_live_uia_tray_hints_in_hosts(host_hwnds: &[HWND]) -> Vec<ExplorerUiaTrayHint> {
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

pub(super) fn match_explorer_uia_hint_status(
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

pub(super) fn matches_explorer_uia_hint(
    guid: Option<&str>,
    tooltip: &str,
    exe_stem: &str,
    hints: &[ExplorerUiaTrayHint],
) -> bool {
    match_explorer_uia_hint_status(guid, tooltip, exe_stem, hints).is_matched()
}


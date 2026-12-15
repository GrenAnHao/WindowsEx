use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::UI::Accessibility::{
    ExpandCollapseState_Expanded, IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
    IUIAutomationTogglePattern, ToggleState_On, TreeScope_Descendants, UIA_ExpandCollapsePatternId,
    UIA_InvokePatternId, UIA_TogglePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW, IsWindow,
    IsWindowVisible, LWA_ALPHA, SW_HIDE, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes,
    SetWindowLongPtrW, ShowWindow, WS_EX_LAYERED, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;

use super::super::click::tray_owner_thread_in_menu_mode;
use super::super::popup_guard::{collect_tray_entry_tree_pids, enumerate_live_tray_popups_filtered};
use super::super::types::TrayIconEntry;
use super::client::with_thread_tray_uia;
use super::matching::find_explorer_tray_content_bridge;

/// Poll interval while waiting for the overflow flyout's XAML tree to populate.
pub(in crate::tray) const TRAY_UIA_OVERFLOW_POLL_MS: u64 = 40;
/// Tight poll right after presenting the flyout, so its UIA tree is picked up as soon as the
/// island loads.
pub(in crate::tray) const TRAY_UIA_OVERFLOW_FAST_POLL_MS: u64 = 5;
/// Upper bound for the overflow flyout to expose its `NotifyIconView` elements.
pub(in crate::tray) const TRAY_UIA_OVERFLOW_WAIT_MS: u64 = 1_400;
/// Upper bound for Explorer's XAML islands to (re)load their UIA trees after being presented.
pub(in crate::tray) const TRAY_UIA_XAML_READY_WAIT_MS: u64 = 1_200;

/// Upper bound (ms) for the deferred overflow-flyout collapse to wait for the application's
/// menu / popup to disappear before collapsing it.
const TRAY_UIA_OVERFLOW_COLLAPSE_WAIT_MS: u64 = 120_000;

/// One-line state of the overflow flyout for diagnostics: visibility, XAML island host, and the
/// RAW element count of its UIA tree (or the UIA error), independent of icon filtering.
pub(super) fn overflow_flyout_uia_diagnostics(overflow: HWND) -> String {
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

/// Collapses an overflow flyout that EXPLORER opened once the application's menu / popup it
/// produced is gone (collapsing earlier cancels that menu). Idempotent: at most one waiter is
/// alive at a time.
pub(super) fn schedule_overflow_flyout_collapse(item: &TrayIconEntry) {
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

/// RAII "transparent native tray show". Presents Explorer's taskbar, the NotifyIcon overflow
/// flyout and both XAML island hosts fully transparent (alpha-0 layered) so their UIA trees load,
/// and on drop restores every style, hides the flyout again and hides the taskbar again if it was
/// hidden before (alpha reset to opaque first, so Explorer's layered state never leaks an alpha-0
/// taskbar into a later restoration).
pub(super) struct NativeTrayShow {
    primary: HWND,
    primary_ex_style: isize,
    pub(super) primary_was_visible: bool,
    overflow_orig_ex_style: Option<(HWND, isize)>,
    /// Island host children we showed ourselves (hidden again on drop).
    content_bridge_shown: Option<HWND>,
    overflow_bridge_shown: Option<HWND>,
}

impl NativeTrayShow {
    pub(super) fn enter() -> Option<Self> {
        let primary = find_explorer_primary_tray_hwnd()?;
        let primary_ex_style = unsafe { GetWindowLongPtrW(primary, GWL_EXSTYLE) };
        let primary_was_visible = unsafe { IsWindowVisible(primary) }.as_bool();
        let mut ctx = Self {
            primary,
            primary_ex_style,
            primary_was_visible,
            overflow_orig_ex_style: None,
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

    pub(super) fn primary_hwnd(&self) -> HWND {
        self.primary
    }

    pub(super) fn ensure_primary_content_bridge(&mut self) {
        self.show_content_bridge_if_hidden();
    }

    pub(super) fn overflow_hwnd(&self) -> Option<HWND> {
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
        if self.overflow_orig_ex_style.is_none() {
            let orig_ex = unsafe { GetWindowLongPtrW(overflow, GWL_EXSTYLE) };
            self.overflow_orig_ex_style = Some((overflow, orig_ex));
        }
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
    pub(super) fn open_overflow_flyout(&mut self) -> Option<(HWND, bool)> {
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
    pub(super) fn hide_overflow_flyout(&mut self) {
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
                if cls != "SystemTray.NormalButton" {
                    continue;
                }
                let auto_id = unsafe { el.CurrentAutomationId() }
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let is_chevron = if auto_id == "SystemTrayIcon" {
                    true
                } else {
                    let name = unsafe { el.CurrentName() }
                        .map(|b| b.to_string())
                        .unwrap_or_default();
                    let name_lower = name.to_ascii_lowercase();
                    name_lower.contains("hidden")
                        || name.contains("隐藏")
                        || name.contains("隱藏")
                };
                if !is_chevron {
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
                let flyout_is_open = expand_state == Some(ExpandCollapseState_Expanded)
                    || toggle_state == Some(ToggleState_On);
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
                            el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(
                                UIA_InvokePatternId,
                            )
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
                            el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(
                                UIA_InvokePatternId,
                            )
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
            if let Some((ov_hwnd, orig_ex)) = self.overflow_orig_ex_style.take()
                && IsWindow(Some(ov_hwnd)).as_bool()
            {
                let _ = SetLayeredWindowAttributes(ov_hwnd, COLORREF(0), 255, LWA_ALPHA);
                SetWindowLongPtrW(ov_hwnd, GWL_EXSTYLE, orig_ex);
            } else if let Some(overflow) = self.overflow_hwnd() {
                let _ = SetLayeredWindowAttributes(overflow, COLORREF(0), 255, LWA_ALPHA);
            }
            if let Some(bridge) = self.content_bridge_shown.take()
                && IsWindow(Some(bridge)).as_bool()
            {
                let _ = ShowWindow(bridge, SW_HIDE);
            }
            if crate::explorer_guard::are_shell_taskbars_hidden() {
                // Keep `Shell_TrayWnd` invisible under the persistent `LWA_ALPHA = 0` cloak while
                // `ExplorerGuard` owns the taskbar; NEVER reset alpha back to 255 here.
                if !self.primary_was_visible {
                    let _ = ShowWindow(self.primary, SW_HIDE);
                }
                let _ = crate::explorer_guard::cloak_tray_hwnd_transparent(self.primary);
            } else {
                // Hide `Shell_TrayWnd` BEFORE restoring `alpha = 255` so DWM never composites a
                // 1-frame opaque native taskbar flash, then restore layered alpha and original
                // `GWL_EXSTYLE`.
                if !self.primary_was_visible {
                    let _ = ShowWindow(self.primary, SW_HIDE);
                }
                let _ = SetLayeredWindowAttributes(self.primary, COLORREF(0), 255, LWA_ALPHA);
                SetWindowLongPtrW(self.primary, GWL_EXSTYLE, self.primary_ex_style);
            }
        }
    }
}

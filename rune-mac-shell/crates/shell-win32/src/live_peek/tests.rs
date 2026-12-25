use std::cell::RefCell;
use std::collections::HashSet;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
enum PeekOpCall {
    Activate(isize, isize),
    Deactivate,
    Wake(isize, isize),
    Reminimize(isize),
    Commit(isize),
}

#[derive(Default)]
struct MockPeekOps {
    live_hwnds: HashSet<isize>,
    minimized_hwnds: HashSet<isize>,
    calls: RefCell<Vec<PeekOpCall>>,
    fail_activate: bool,
}

impl LivePeekOps for MockPeekOps {
    fn is_live_window(&self, hwnd: isize) -> bool {
        self.live_hwnds.contains(&hwnd)
    }

    fn is_window_minimized(&self, hwnd: isize) -> bool {
        self.minimized_hwnds.contains(&hwnd)
    }

    fn activate_window_peek(&self, target_hwnd: isize, topmost_hwnd: isize) -> bool {
        self.calls
            .borrow_mut()
            .push(PeekOpCall::Activate(target_hwnd, topmost_hwnd));
        !self.fail_activate
    }

    fn deactivate_peek(&self) -> bool {
        self.calls.borrow_mut().push(PeekOpCall::Deactivate);
        true
    }

    fn wake_minimized_for_peek(&self, hwnd: isize, topmost_hwnd: isize) -> bool {
        self.calls
            .borrow_mut()
            .push(PeekOpCall::Wake(hwnd, topmost_hwnd));
        true
    }

    fn reminimize_after_peek(&self, hwnd: isize) {
        self.calls.borrow_mut().push(PeekOpCall::Reminimize(hwnd));
    }

    fn commit_woken_for_restore(&self, hwnd: isize) {
        self.calls.borrow_mut().push(PeekOpCall::Commit(hwnd));
    }
}

#[test]
fn session_deduplicates_same_card_cross_fades_between_cards_and_clears_on_leave() {
    let mut ops = MockPeekOps::default();
    ops.live_hwnds.extend([0x101, 0x202]);
    let mut session = LivePeekSession::new();

    assert_eq!(
        session.sync_target_with(None, 0x900, &ops),
        LivePeekTransition::Unchanged
    );
    assert!(ops.calls.borrow().is_empty());

    assert_eq!(
        session.sync_target_with(Some(0x101), 0x900, &ops),
        LivePeekTransition::Activated(0x101)
    );
    assert_eq!(session.active_hwnd(), Some(0x101));
    assert_eq!(
        session.sync_target_with(Some(0x101), 0x900, &ops),
        LivePeekTransition::Unchanged
    );
    assert_eq!(ops.calls.borrow().len(), 1);

    assert_eq!(
        session.sync_target_with(Some(0x202), 0x900, &ops),
        LivePeekTransition::Activated(0x202)
    );
    assert_eq!(session.active_hwnd(), Some(0x202));
    assert_eq!(
        *ops.calls.borrow(),
        vec![
            PeekOpCall::Activate(0x101, 0x900),
            PeekOpCall::Activate(0x202, 0x900),
        ]
    );

    assert_eq!(
        session.sync_target_with(None, 0x900, &ops),
        LivePeekTransition::Deactivated
    );
    assert_eq!(session.active_hwnd(), None);
    assert_eq!(
        session.sync_target_with(None, 0x900, &ops),
        LivePeekTransition::Unchanged
    );
    assert_eq!(
        *ops.calls.borrow(),
        vec![
            PeekOpCall::Activate(0x101, 0x900),
            PeekOpCall::Activate(0x202, 0x900),
            PeekOpCall::Deactivate,
        ]
    );
}

#[test]
fn minimized_card_wakes_on_hover_reminimizes_on_switch_or_leave_and_commits_on_click() {
    let mut ops = MockPeekOps::default();
    ops.live_hwnds.extend([0x101, 0x202, 0x303]);
    ops.minimized_hwnds.extend([0x101, 0x202]);
    let mut session = LivePeekSession::new();

    // 1. Hover minimized 0x101 -> activates peek and wakes 0x101.
    assert_eq!(
        session.sync_target_with(Some(0x101), 0x900, &ops),
        LivePeekTransition::Activated(0x101)
    );
    assert_eq!(session.woken_minimized_hwnd(), Some(0x101));

    // 2. Switch directly to visible 0x303 -> re-minimizes 0x101 without intermediate deactivate.
    assert_eq!(
        session.sync_target_with(Some(0x303), 0x900, &ops),
        LivePeekTransition::Activated(0x303)
    );
    assert_eq!(session.woken_minimized_hwnd(), None);

    // 3. Hover minimized 0x202 -> wakes 0x202, leave -> re-minimizes 0x202 and deactivates.
    assert_eq!(
        session.sync_target_with(Some(0x202), 0x900, &ops),
        LivePeekTransition::Activated(0x202)
    );
    assert_eq!(
        session.sync_target_with(None, 0x900, &ops),
        LivePeekTransition::Deactivated
    );
    assert_eq!(
        *ops.calls.borrow(),
        vec![
            PeekOpCall::Activate(0x101, 0x900),
            PeekOpCall::Wake(0x101, 0x900),
            PeekOpCall::Activate(0x303, 0x900),
            PeekOpCall::Reminimize(0x101),
            PeekOpCall::Activate(0x202, 0x900),
            PeekOpCall::Wake(0x202, 0x900),
            PeekOpCall::Reminimize(0x202),
            PeekOpCall::Deactivate,
        ]
    );

    // 4. Hover minimized 0x101 and click-commit -> commits and deactivates with ZERO re-minimize;
    //    subsequent clear is a no-op.
    ops.calls.borrow_mut().clear();
    assert_eq!(
        session.sync_target_with(Some(0x101), 0x900, &ops),
        LivePeekTransition::Activated(0x101)
    );
    assert!(session.commit_woken_target_with(0x101, &ops));
    assert_eq!(session.woken_minimized_hwnd(), None);
    assert_eq!(session.active_hwnd(), None);
    assert_eq!(
        session.sync_target_with(None, 0x900, &ops),
        LivePeekTransition::Unchanged
    );
    assert_eq!(
        *ops.calls.borrow(),
        vec![
            PeekOpCall::Activate(0x101, 0x900),
            PeekOpCall::Wake(0x101, 0x900),
            PeekOpCall::Commit(0x101),
            PeekOpCall::Deactivate,
        ]
    );
}

#[test]
fn dead_or_closed_target_window_deactivates_active_peek_safely() {
    let mut ops = MockPeekOps::default();
    ops.live_hwnds.insert(0x101);
    let mut session = LivePeekSession::new();

    assert_eq!(
        session.sync_target_with(Some(0x101), 0x900, &ops),
        LivePeekTransition::Activated(0x101)
    );
    assert_eq!(
        session.sync_target_with(Some(0xDEAD), 0x900, &ops),
        LivePeekTransition::Deactivated
    );
    assert_eq!(session.active_hwnd(), None);
}

#[test]
fn dwmapi_ordinal_113_resolves_on_windows_11() {
    assert!(
        resolve_dwmp_activate_live_preview().is_some(),
        "dwmapi.dll ordinal #113 (DwmpActivateLivePreview) must resolve on Windows"
    );
}

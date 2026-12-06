//! Topmost Z-order coalescing across rapid WinEvent bursts.

/// Same-frame coalescing window (`16 ms`) for `EVENT_SYSTEM_FOREGROUND` /
/// `EVENT_SYSTEM_MINIMIZESTART` / `EVENT_SYSTEM_MINIMIZEEND` topmost re-assertion bursts.
pub const TOPMOST_REASSERT_COALESCE_MS: u64 = 16;

/// Coalesces rapid bursts of WinEvent Z-order notifications arriving within `< 16 ms` into a
/// single topmost evaluation without dropping the final trailing event.
#[derive(Debug, Clone, Default)]
pub struct TopmostReassertCoalescer {
    pending: bool,
    last_evaluated_ms: Option<u64>,
}

impl TopmostReassertCoalescer {
    /// Creates an idle coalescer with no pending events.
    pub const fn new() -> Self {
        Self {
            pending: false,
            last_evaluated_ms: None,
        }
    }

    /// Records an incoming WinEvent (`FOREGROUND` / `MINIMIZESTART` / `MINIMIZEEND`) at `now_ms`.
    #[inline]
    pub fn note_event(&mut self, _now_ms: u64) {
        self.pending = true;
    }

    /// Consumes pending WinEvents when at least [`TOPMOST_REASSERT_COALESCE_MS`] (`16 ms`) has
    /// elapsed since the previous evaluation (leading edge runs immediately; bursts arriving
    /// within `< 16 ms` coalesce into a single trailing evaluation once the frame window ends).
    #[inline]
    pub fn take_due(&mut self, now_ms: u64) -> bool {
        if !self.pending {
            return false;
        }
        if let Some(last_ms) = self.last_evaluated_ms
            && now_ms.saturating_sub(last_ms) < TOPMOST_REASSERT_COALESCE_MS
        {
            return false;
        }
        self.pending = false;
        self.last_evaluated_ms = Some(now_ms);
        true
    }

    /// Returns `true` when one or more coalesced WinEvents are waiting for the next frame slot.
    #[inline]
    pub const fn has_pending(&self) -> bool {
        self.pending
    }
}

/// Evaluates a coalesced WinEvent Z-order burst against `shell_hwnds`, routing each handle through
/// [`shell_compositor::ensure_shell_overlay_topmost_with`] (`needs_topmost_raise` guard).
///
/// Returns the number of handles that actually required a `SetWindowPos(HWND_TOPMOST)` raise
/// (`0` when coalesced away or when every shell overlay is already above all non-Topmost external
/// windows).
#[allow(dead_code)]
pub fn evaluate_coalesced_topmost_with<O: shell_compositor::TopmostZOrderOps + ?Sized>(
    coalescer: &mut TopmostReassertCoalescer,
    now_ms: u64,
    shell_hwnds: &[isize],
    ops: &O,
) -> usize {
    if !coalescer.take_due(now_ms) {
        return 0;
    }
    let mut raised = 0usize;
    for &hwnd in shell_hwnds {
        if hwnd != 0
            && matches!(
                shell_compositor::ensure_shell_overlay_topmost_with(hwnd, ops),
                Ok(true)
            )
        {
            raised += 1;
        }
    }
    raised
}

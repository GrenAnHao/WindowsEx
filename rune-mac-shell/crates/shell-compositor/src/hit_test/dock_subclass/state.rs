//! Shared lock-free / synchronized state bound to `dwRefData` for Dock [`super::subclass::subclass_proc`].

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock, TryLockError};
use std::time::Instant;

use windows::Win32::Foundation::HWND;

use crate::timer::HighResTimerPeriodGuard;
use crate::window_style::get_hwnd_dpi_scale;

use super::super::geometry::{InteractiveHitRegions, PointerModifiers};
use super::super::guards::PendingDpiSlot;
use super::super::menu_surface::DisplayChangeHook;
use super::super::setting_change::DisplayChangeKind;
use super::events::{
    DockDragCancelHook, DockDragCaptureCancelReason, DockSurfaceEvent, DockSurfaceEventHook,
};

#[derive(Debug, Clone)]
pub(super) struct DockPressState {
    pub(super) down_client_px: (i32, i32),
    pub(super) down_physical_cursor_px: Option<(i32, i32)>,
    pub(super) down_at: Instant,
    pub(super) modifiers: PointerModifiers,
    pub(super) moved_beyond_threshold: bool,
    pub(super) long_press_fired: bool,
}

/// Shared state passed via `dwRefData` to [`super::subclass::subclass_proc`].
pub(super) struct SubclassState {
    pub(super) regions: InteractiveHitRegions,
    /// Ensures the subclass's `Arc` refcount is reclaimed exactly once across `WM_NCDESTROY` and `Drop`.
    pub(super) detached: AtomicBool,
    pub(super) file_drop_enabled: AtomicBool,
    pub(super) long_press_enabled: AtomicBool,
    pub(super) dock_hovered: Arc<AtomicBool>,
    pub(super) pointer_dirty: Arc<AtomicBool>,
    pub(super) vsync_hover_sampling: AtomicBool,
    pub(super) has_active_press: AtomicBool,
    pub(super) cached_dpi_scale_bits: AtomicU32,
    pub(super) tracking_mouse_leave: AtomicBool,
    pub(super) anim_timer_active: AtomicBool,
    pub(super) anim_timer_period: Mutex<Option<HighResTimerPeriodGuard>>,
    pub(super) state_update_pending: AtomicBool,
    pub(super) pointer_drag_capturing: AtomicBool,
    pub(super) is_repositioning_hwnd: Arc<AtomicBool>,
    pub(super) paint_suppressed: AtomicBool,
    pub(super) pending_dpi: Arc<PendingDpiSlot>,
    pub(super) on_event: RwLock<Option<DockSurfaceEventHook>>,
    pub(super) on_drag_cancel: RwLock<Option<DockDragCancelHook>>,
    pub(super) on_display_change: RwLock<Option<DisplayChangeHook>>,
    pub(super) active_press: Mutex<Option<DockPressState>>,
    pub(super) epoch: Instant,
}

impl SubclassState {
    #[inline]
    pub(super) fn cached_dpi_scale(&self, hwnd: HWND) -> f32 {
        let s = f32::from_bits(self.cached_dpi_scale_bits.load(Ordering::Acquire));
        if s.is_finite() && s >= 0.5 {
            s
        } else {
            let live = get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5);
            self.cached_dpi_scale_bits
                .store(live.to_bits(), Ordering::Release);
            live
        }
    }

    #[inline]
    pub(super) fn update_cached_dpi_scale(&self, scale: f32) {
        if scale.is_finite() && scale >= 0.5 {
            self.cached_dpi_scale_bits
                .store(scale.to_bits(), Ordering::Release);
        }
    }

    pub(super) fn emit(&self, event: DockSurfaceEvent) {
        let cb = self
            .on_event
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(event);
        }
    }

    pub(super) fn emit_drag_cancel(&self, reason: DockDragCaptureCancelReason) {
        let cb = self
            .on_drag_cancel
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(reason);
        }
    }

    pub(super) fn try_emit_display_change(&self, kind: DisplayChangeKind) {
        let cb = match self.on_display_change.try_read() {
            Ok(guard) => guard.clone(),
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().clone(),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(cb) = cb {
            cb(kind);
        }
    }

    pub(super) fn take_drag_cancel_hook(&self) -> Option<DockDragCancelHook> {
        self.on_drag_cancel
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    pub(super) fn clear_hooks(&self) {
        *self
            .on_event
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .on_drag_cancel
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .on_display_change
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub(super) fn elapsed_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }
}

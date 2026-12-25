//! Event-driven live `Windows.Graphics.Capture` thumbnail streaming worker for `WindowFan`.
//!
//! - Captures each non-minimized card's per-window DWM surface via `LiveWindowCapture`
//!   (remaining live even while occluded or during `DwmpActivateLivePreview` desktop peek).
//! - Keeps minimized cards as dormant wakeable slots after Frame-0 Genie cache hydration; when
//!   hover-peek temporarily wakes a minimized window (`!IsIconic`), lazily opens a live WGC
//!   stream and immediately closes it + flushes cache as soon as hover leaves.
//! - GPU-downscales frames to `<= 384x260` straight-alpha RGBA8 via [`WgcThumbnailDownscaler`]
//!   before staging readback and pushes Frame 2+ directly into the card's bound [`rune::Pixels`]
//!   handle via `Pixels::replace` (zero view-tree rebuilds, zero per-frame heap allocations).

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use shell_ui::{RgbaImage, WINDOW_FAN_MAX_CARDS};
use shell_win32::{
    capture_window_bgra, downscale_bgra_to_rgba_thumbnail, is_live_window,
    window_snapshot_body_is_dead,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsIconic};

use crate::os_services::live_window_capture::{
    LiveWindowCapture, WgcThumbnailDownscaler, create_shared_wgc_d3d11_device,
};
use crate::state::{ShellRuntime, WINDOW_FAN_THUMB_MAX_H, WINDOW_FAN_THUMB_MAX_W};

/// Target frame interval (`~30 FPS`) for the hovered card or when `<= 2` live cards are open.
pub(crate) const ACTIVE_STREAM_INTERVAL: Duration = Duration::from_micros(33_333);
/// Target frame interval (`~15 FPS`) for unhovered sibling cards when `3..=8` live cards are open.
pub(crate) const SIBLING_STREAM_INTERVAL: Duration = Duration::from_micros(66_667);
/// Timeout waiting for the first valid WGC frame before falling back once to `PrintWindow`.
const INITIAL_WGC_FALLBACK_TIMEOUT: Duration = Duration::from_millis(180);
/// Poll interval while waiting for a hovered minimized window's async wake to clear `IsIconic`.
const WAKE_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Upper bound waiting for a hovered minimized window to clear `IsIconic`.
const WAKE_POLL_TIMEOUT: Duration = Duration::from_millis(240);
/// Interval refreshing `WindowPreviewCache` during continuous motion so reopens start fresh.
const PREVIEW_CACHE_REFRESH_INTERVAL: Duration = Duration::from_millis(500);
/// Upper bound on condvar wait while at least one WGC stream is open (liveness/minimize checks).
const IDLE_HEARTBEAT_WAIT: Duration = Duration::from_millis(250);

/// Assigns the per-card refresh interval: `~30 FPS` for the currently hovered card (or all cards
/// when at most 2 live cards are visible), and `~15 FPS` for unhovered sibling cards.
#[inline]
pub(crate) fn stream_frame_interval(
    live_card_count: usize,
    card_hwnd: isize,
    hovered_hwnd: isize,
) -> Duration {
    if live_card_count <= 2 || (hovered_hwnd != 0 && card_hwnd == hovered_hwnd) {
        ACTIVE_STREAM_INTERVAL
    } else {
        SIBLING_STREAM_INTERVAL
    }
}

enum SlotPixelTarget {
    Binding {
        newer_frame: Option<(u32, u32, Vec<u8>)>,
    },
    Bound(rune::Pixels),
    Detached,
}

struct StreamSyncSignals {
    dirty_mask: Arc<AtomicU64>,
    closed_mask: Arc<AtomicU64>,
    wake_pair: Arc<(Mutex<u64>, Condvar)>,
}

#[derive(Default)]
struct LazyWgcGpu {
    d3d: Option<ID3D11Device>,
    downscaler: Option<WgcThumbnailDownscaler>,
    attempted: bool,
}

impl LazyWgcGpu {
    fn ensure(&mut self) -> (Option<&ID3D11Device>, Option<&WgcThumbnailDownscaler>) {
        if !self.attempted {
            self.attempted = true;
            let d3d = create_shared_wgc_d3d11_device().ok();
            let downscaler = d3d.as_ref().and_then(|dev| {
                WgcThumbnailDownscaler::new(dev, WINDOW_FAN_THUMB_MAX_W, WINDOW_FAN_THUMB_MAX_H)
                    .ok()
            });
            self.d3d = d3d;
            self.downscaler = downscaler;
        }
        (self.d3d.as_ref(), self.downscaler.as_ref())
    }
}

struct LiveStreamSlot {
    hwnd: isize,
    pid: u32,
    bit: u64,
    started_minimized: bool,
    dead: bool,
    wake_poll_until: Option<Instant>,
    wake_fallback_done: bool,
    capture: Option<LiveWindowCapture>,
    pixel_target: Option<Arc<Mutex<SlotPixelTarget>>>,
    spare_rgba: Vec<u8>,
    pending_dirty: bool,
    has_delivered_frame: bool,
    fallback_deadline: Instant,
    last_emit_at: Option<Instant>,
    last_cache_at: Option<Instant>,
    cache_dirty: bool,
}

impl LiveStreamSlot {
    fn new(hwnd: isize, bit: u64, started_minimized: bool, now: Instant) -> Self {
        Self {
            hwnd,
            pid: query_hwnd_pid(hwnd),
            bit,
            started_minimized,
            dead: false,
            wake_poll_until: None,
            wake_fallback_done: false,
            capture: None,
            pixel_target: None,
            spare_rgba: Vec::new(),
            pending_dirty: false,
            has_delivered_frame: false,
            fallback_deadline: now + INITIAL_WGC_FALLBACK_TIMEOUT,
            last_emit_at: None,
            last_cache_at: None,
            cache_dirty: false,
        }
    }
}

fn query_hwnd_pid(hwnd: isize) -> u32 {
    if hwnd == 0 || !is_live_window(hwnd) {
        return 0;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
    }
    pid
}

fn signal_wake(wake_pair: &(Mutex<u64>, Condvar)) {
    let mut seq = wake_pair.0.lock().unwrap_or_else(|e| e.into_inner());
    *seq = seq.wrapping_add(1);
    drop(seq);
    wake_pair.1.notify_all();
}

fn start_wgc_for_slot(
    bit: u64,
    hwnd: isize,
    shared_d3d: Option<&ID3D11Device>,
    signals: &StreamSyncSignals,
) -> Result<LiveWindowCapture, String> {
    let dirty_cb = Arc::clone(&signals.dirty_mask);
    let wake_frame = Arc::clone(&signals.wake_pair);
    let on_frame: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if (dirty_cb.fetch_or(bit, Ordering::AcqRel) & bit) == 0 {
            signal_wake(&wake_frame);
        }
    });
    let closed_cb = Arc::clone(&signals.closed_mask);
    let wake_close = Arc::clone(&signals.wake_pair);
    let on_closed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        closed_cb.fetch_or(bit, Ordering::AcqRel);
        signal_wake(&wake_close);
    });
    LiveWindowCapture::start_with_callbacks(hwnd, shared_d3d, Some(on_frame), Some(on_closed))
}

fn push_one_shot_thumbnail(req_id: u64, hwnd: isize, img: RgbaImage, runtime: &Arc<ShellRuntime>) {
    if runtime.current_fan_request_id() != req_id {
        return;
    }
    let rt_check = Arc::clone(runtime);
    runtime.popover_handle.update_if(move |state, _| {
        if rt_check.current_fan_request_id() != req_id {
            return false;
        }
        state.update_window_fan_thumbnail(hwnd, img)
    });
}

fn hydrate_minimized_card(
    req_id: u64,
    hwnd: isize,
    genie_client: Option<&crate::genie_actor::GenieActorClient>,
    runtime: &Arc<ShellRuntime>,
) {
    if runtime.peek_window_fan_preview(hwnd).is_some() {
        return;
    }
    let Some(img) = genie_client
        .and_then(|client| client.load_preview_snapshot(hwnd))
        .filter(|s| !window_snapshot_body_is_dead(s.width, s.height, s.w_px, &s.bgra))
        .and_then(|snap| runtime.refresh_window_fan_minimized_from_bgra(hwnd, &snap))
    else {
        return;
    };
    push_one_shot_thumbnail(req_id, hwnd, img, runtime);
}

fn fallback_single_print_window(req_id: u64, hwnd: isize, runtime: &Arc<ShellRuntime>) {
    if runtime.current_fan_request_id() != req_id
        || !is_live_window(hwnd)
        || unsafe { IsIconic(HWND(hwnd as *mut c_void)) }.as_bool()
    {
        return;
    }
    let Some(snap) = capture_window_bgra(hwnd)
        .filter(|s| !window_snapshot_body_is_dead(s.width, s.height, s.w_px, &s.bgra))
    else {
        return;
    };
    let Some((w, h, rgba)) =
        downscale_bgra_to_rgba_thumbnail(&snap, WINDOW_FAN_THUMB_MAX_W, WINDOW_FAN_THUMB_MAX_H)
    else {
        return;
    };
    let Some(img) = RgbaImage::new(w, h, rgba) else {
        return;
    };
    runtime.store_window_fan_preview(hwnd, snap.pid, img.clone());
    push_one_shot_thumbnail(req_id, hwnd, img, runtime);
}

fn bind_first_live_frame(
    req_id: u64,
    slot: &mut LiveStreamSlot,
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    now: Instant,
    runtime: &Arc<ShellRuntime>,
) {
    let Some(img) = RgbaImage::new(w, h, rgba) else {
        return;
    };
    runtime.store_window_fan_preview(slot.hwnd, slot.pid, img.clone());
    slot.last_cache_at = Some(now);
    slot.cache_dirty = false;

    let target = Arc::new(Mutex::new(SlotPixelTarget::Binding { newer_frame: None }));
    slot.pixel_target = Some(Arc::clone(&target));

    let rt_check = Arc::clone(runtime);
    let hwnd = slot.hwnd;
    runtime.popover_handle.update_if(move |state, _| {
        if rt_check.current_fan_request_id() != req_id {
            *target.lock().unwrap_or_else(|e| e.into_inner()) = SlotPixelTarget::Detached;
            return false;
        }
        let Some(px) = state.bind_window_fan_thumbnail_stream(hwnd, img) else {
            *target.lock().unwrap_or_else(|e| e.into_inner()) = SlotPixelTarget::Detached;
            return false;
        };
        let pending = {
            let mut guard = target.lock().unwrap_or_else(|e| e.into_inner());
            let newer = match &mut *guard {
                SlotPixelTarget::Binding { newer_frame } => newer_frame.take(),
                _ => None,
            };
            *guard = SlotPixelTarget::Bound(px.clone());
            newer
        };
        if let Some((nw, nh, nrgba)) = pending {
            px.set(nw, nh, nrgba);
        }
        true
    });
}

fn publish_live_frame(
    req_id: u64,
    slot: &mut LiveStreamSlot,
    w: u32,
    h: u32,
    now: Instant,
    runtime: &Arc<ShellRuntime>,
) {
    let frame_bytes = std::mem::take(&mut slot.spare_rgba);
    if slot.pixel_target.is_none() {
        bind_first_live_frame(req_id, slot, w, h, frame_bytes, now, runtime);
        return;
    }

    let target_arc = slot.pixel_target.as_ref().expect("checked is_some");
    enum Action {
        Replace(rune::Pixels, Vec<u8>),
        Queued,
        Detached,
    }
    let action = {
        let mut guard = target_arc.lock().unwrap_or_else(|e| e.into_inner());
        match &mut *guard {
            SlotPixelTarget::Bound(px) => Action::Replace(px.clone(), frame_bytes),
            SlotPixelTarget::Binding { newer_frame } => {
                *newer_frame = Some((w, h, frame_bytes));
                Action::Queued
            }
            SlotPixelTarget::Detached => Action::Detached,
        }
    };
    match action {
        Action::Replace(px, bytes) => {
            let refresh_cache = slot
                .last_cache_at
                .is_none_or(|t| now.saturating_duration_since(t) >= PREVIEW_CACHE_REFRESH_INTERVAL);
            if refresh_cache && let Some(img) = RgbaImage::new(w, h, bytes.clone()) {
                runtime.store_window_fan_preview(slot.hwnd, slot.pid, img);
                slot.last_cache_at = Some(now);
                slot.cache_dirty = false;
            } else {
                slot.cache_dirty = true;
            }
            slot.spare_rgba = px.replace(w, h, bytes);
        }
        Action::Queued => {
            slot.cache_dirty = true;
        }
        Action::Detached => {
            if let Some(mut cap) = slot.capture.take() {
                cap.close();
            }
        }
    }
}

fn flush_single_slot_cache(slot: &mut LiveStreamSlot, runtime: &ShellRuntime) {
    if !slot.cache_dirty {
        return;
    }
    let maybe_px = slot.pixel_target.as_ref().and_then(|target| {
        let guard = target.lock().unwrap_or_else(|e| e.into_inner());
        match &*guard {
            SlotPixelTarget::Bound(px) => Some(px.clone()),
            _ => None,
        }
    });
    if let Some(px) = maybe_px
        && let Some((w, h, rgba)) = px.to_rgba()
        && let Some(img) = RgbaImage::new(w, h, rgba)
    {
        runtime.store_window_fan_preview(slot.hwnd, slot.pid, img);
        slot.cache_dirty = false;
    }
}

fn flush_dirty_caches_and_close_slots(slots: &mut [LiveStreamSlot], runtime: &ShellRuntime) {
    for slot in slots {
        if let Some(mut cap) = slot.capture.take() {
            cap.close();
        }
        flush_single_slot_cache(slot, runtime);
    }
}

fn build_initial_slots(
    req_id: u64,
    targets: Vec<(isize, bool)>,
    gpu: &mut LazyWgcGpu,
    signals: &StreamSyncSignals,
    runtime: &Arc<ShellRuntime>,
) -> Vec<LiveStreamSlot> {
    let genie_client = runtime.genie_client();
    let mut slots = Vec::with_capacity(WINDOW_FAN_MAX_CARDS);
    let now = Instant::now();
    for (idx, (hwnd, is_minimized)) in targets.into_iter().take(WINDOW_FAN_MAX_CARDS).enumerate() {
        if runtime.current_fan_request_id() != req_id || runtime.is_shell_quitting() {
            break;
        }
        if hwnd == 0 {
            continue;
        }
        let bit = 1u64 << idx;
        if is_minimized {
            hydrate_minimized_card(req_id, hwnd, genie_client.as_ref(), runtime);
            slots.push(LiveStreamSlot::new(hwnd, bit, true, now));
            continue;
        }
        let (d3d, downscaler) = gpu.ensure();
        if d3d.is_none() || downscaler.is_none() {
            fallback_single_print_window(req_id, hwnd, runtime);
            continue;
        }
        match start_wgc_for_slot(bit, hwnd, d3d, signals) {
            Ok(cap) => {
                let mut slot = LiveStreamSlot::new(hwnd, bit, false, now);
                slot.capture = Some(cap);
                slots.push(slot);
            }
            Err(_) => {
                fallback_single_print_window(req_id, hwnd, runtime);
            }
        }
    }
    slots
}

fn sync_dormant_minimized_slot(
    req_id: u64,
    slot: &mut LiveStreamSlot,
    hovered_hwnd: isize,
    now: Instant,
    gpu: &mut LazyWgcGpu,
    signals: &StreamSyncSignals,
    runtime: &Arc<ShellRuntime>,
) -> Option<Instant> {
    if hovered_hwnd != slot.hwnd {
        slot.wake_poll_until = None;
        slot.wake_fallback_done = false;
        if slot.capture.is_some() {
            slot.pending_dirty = false;
            if let Some(mut cap) = slot.capture.take() {
                cap.close();
            }
            flush_single_slot_cache(slot, runtime);
        }
        return None;
    }
    if slot.capture.is_some() || slot.dead || slot.wake_fallback_done {
        return None;
    }
    if !is_live_window(slot.hwnd) {
        slot.dead = true;
        return None;
    }
    if unsafe { IsIconic(HWND(slot.hwnd as *mut c_void)) }.as_bool() {
        let deadline = *slot.wake_poll_until.get_or_insert(now + WAKE_POLL_TIMEOUT);
        if now < deadline {
            return Some(now + WAKE_POLL_INTERVAL);
        }
        slot.wake_fallback_done = true;
        return None;
    }
    slot.wake_poll_until = None;
    let (d3d, downscaler) = gpu.ensure();
    if d3d.is_none() || downscaler.is_none() {
        slot.wake_fallback_done = true;
        fallback_single_print_window(req_id, slot.hwnd, runtime);
        return None;
    }
    match start_wgc_for_slot(slot.bit, slot.hwnd, d3d, signals) {
        Ok(cap) => {
            slot.capture = Some(cap);
            slot.has_delivered_frame = false;
            slot.fallback_deadline = now + INITIAL_WGC_FALLBACK_TIMEOUT;
            slot.last_emit_at = None;
            slot.pending_dirty = false;
        }
        Err(_) => {
            slot.wake_fallback_done = true;
            fallback_single_print_window(req_id, slot.hwnd, runtime);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn poll_active_slot(
    req_id: u64,
    slot: &mut LiveStreamSlot,
    dirty: u64,
    closed: u64,
    live_count: usize,
    hovered_hwnd: isize,
    now: Instant,
    downscaler: Option<&WgcThumbnailDownscaler>,
    runtime: &Arc<ShellRuntime>,
) -> Option<Instant> {
    slot.capture.as_ref()?;
    if (closed & slot.bit) != 0 || !is_live_window(slot.hwnd) {
        slot.pending_dirty = false;
        slot.dead = true;
        if let Some(mut cap) = slot.capture.take() {
            cap.close();
        }
        flush_single_slot_cache(slot, runtime);
        return None;
    }
    if unsafe { IsIconic(HWND(slot.hwnd as *mut c_void)) }.as_bool() {
        slot.pending_dirty = false;
        if let Some(mut cap) = slot.capture.take() {
            cap.close();
        }
        flush_single_slot_cache(slot, runtime);
        return None;
    }
    if (dirty & slot.bit) != 0 {
        slot.pending_dirty = true;
    }

    let mut next_due: Option<Instant> = None;
    if slot.pending_dirty {
        let interval = stream_frame_interval(live_count, slot.hwnd, hovered_hwnd);
        if let Some(last) = slot.last_emit_at
            && now.saturating_duration_since(last) < interval
        {
            next_due = Some(last + interval);
        } else {
            slot.pending_dirty = false;
            if let Some(ds) = downscaler
                && let Some(frame) = slot.capture.as_ref().and_then(|c| c.take_latest_frame())
            {
                let scaled = ds.downscale_wgc_frame_into(slot.hwnd, &frame, &mut slot.spare_rgba);
                drop(frame);
                if let Some((dw, dh, vis_w_px)) = scaled
                    && !window_snapshot_body_is_dead(dw, dh, vis_w_px, &slot.spare_rgba)
                {
                    slot.has_delivered_frame = true;
                    slot.last_emit_at = Some(now);
                    publish_live_frame(req_id, slot, dw, dh, now, runtime);
                }
            }
        }
    }

    if !slot.has_delivered_frame && slot.capture.is_some() {
        if now >= slot.fallback_deadline {
            slot.pending_dirty = false;
            slot.wake_fallback_done = slot.started_minimized;
            if let Some(mut cap) = slot.capture.take() {
                cap.close();
            }
            fallback_single_print_window(req_id, slot.hwnd, runtime);
            return None;
        }
        next_due = Some(next_due.map_or(slot.fallback_deadline, |d| d.min(slot.fallback_deadline)));
    }
    next_due
}

/// Runs the bounded live WGC thumbnail streaming session on an MTA worker thread until `req_id`
/// is invalidated, the shell begins quitting, or no live/wakeable slots remain.
pub(super) fn run_window_fan_live_stream(
    req_id: u64,
    targets: Vec<(isize, bool)>,
    runtime: Arc<ShellRuntime>,
) {
    if runtime.current_fan_request_id() != req_id || runtime.is_shell_quitting() {
        return;
    }

    let signals = StreamSyncSignals {
        dirty_mask: Arc::new(AtomicU64::new(0)),
        closed_mask: Arc::new(AtomicU64::new(0)),
        wake_pair: runtime.window_fan_stream_wake(),
    };
    let mut gpu = LazyWgcGpu::default();
    let mut slots = build_initial_slots(req_id, targets, &mut gpu, &signals, &runtime);

    while runtime.current_fan_request_id() == req_id && !runtime.is_shell_quitting() {
        let dirty = signals.dirty_mask.swap(0, Ordering::AcqRel);
        let closed = signals.closed_mask.swap(0, Ordering::AcqRel);
        let hovered_hwnd = runtime.hovered_window_fan_hwnd();
        let now = Instant::now();
        let mut next_due: Option<Instant> = None;

        for slot in &mut slots {
            if slot.started_minimized
                && let Some(due) = sync_dormant_minimized_slot(
                    req_id,
                    slot,
                    hovered_hwnd,
                    now,
                    &mut gpu,
                    &signals,
                    &runtime,
                )
            {
                next_due = Some(next_due.map_or(due, |cur| cur.min(due)));
            }
        }

        let active_captures = slots.iter().filter(|s| s.capture.is_some()).count();
        for slot in &mut slots {
            if let Some(due) = poll_active_slot(
                req_id,
                slot,
                dirty,
                closed,
                active_captures,
                hovered_hwnd,
                now,
                gpu.downscaler.as_ref(),
                &runtime,
            ) {
                next_due = Some(next_due.map_or(due, |cur| cur.min(due)));
            }
        }

        let has_active_or_wakeable = slots
            .iter()
            .any(|s| s.capture.is_some() || (s.started_minimized && !s.dead));
        if !has_active_or_wakeable {
            break;
        }

        let active_now = slots.iter().filter(|s| s.capture.is_some()).count();
        let guard = signals
            .wake_pair
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if runtime.current_fan_request_id() != req_id
            || runtime.is_shell_quitting()
            || signals.dirty_mask.load(Ordering::Acquire) != 0
            || signals.closed_mask.load(Ordering::Acquire) != 0
        {
            continue;
        }
        if active_now == 0 && next_due.is_none() {
            drop(signals.wake_pair.1.wait(guard));
        } else {
            let wait_dur = next_due.map_or(IDLE_HEARTBEAT_WAIT, |due| {
                due.saturating_duration_since(Instant::now())
                    .min(IDLE_HEARTBEAT_WAIT)
            });
            if !wait_dur.is_zero() {
                let _ = signals.wake_pair.1.wait_timeout(guard, wait_dur);
            }
        }
    }

    flush_dirty_caches_and_close_slots(&mut slots, &runtime);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_frame_interval_prioritizes_hovered_and_small_fans() {
        assert_eq!(stream_frame_interval(1, 100, 0), ACTIVE_STREAM_INTERVAL);
        assert_eq!(stream_frame_interval(2, 100, 200), ACTIVE_STREAM_INTERVAL);
        assert_eq!(stream_frame_interval(3, 100, 100), ACTIVE_STREAM_INTERVAL);
        assert_eq!(stream_frame_interval(3, 200, 100), SIBLING_STREAM_INTERVAL);
        assert_eq!(stream_frame_interval(8, 200, 0), SIBLING_STREAM_INTERVAL);
    }
}

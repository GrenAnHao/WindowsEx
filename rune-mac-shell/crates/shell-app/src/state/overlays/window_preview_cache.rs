//! LRU cache and WGC-first background capture worker for Dock WindowFan live & minimized last-frame previews.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shell_ui::RgbaImage;
use shell_win32::{
    WindowBgraSnapshot, capture_window_bgra, downscale_bgra_to_rgba_thumbnail, is_live_window,
    window_snapshot_body_is_dead,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsIconic};

use crate::os_services::live_window_capture::{
    capture_single_bgra_frame_with_device, create_shared_wgc_d3d11_device,
};

pub(crate) const WINDOW_FAN_THUMB_MAX_W: u32 = 384;
pub(crate) const WINDOW_FAN_THUMB_MAX_H: u32 = 260;
const MAX_PREVIEW_CACHE_ENTRIES: usize = 48;
const BACKGROUND_CAPTURE_THROTTLE_MS: u64 = 2000;
const BACKGROUND_CAPTURE_QUEUE_CAP: usize = 8;
const WGC_SINGLE_FRAME_TIMEOUT: Duration = Duration::from_millis(180);

/// Clamped `height / width * 1000` aspect ratio matching `WindowFanCard::with_aspect_ratio`.
#[inline]
pub(crate) fn compute_clamped_aspect_ratio_milli(width: u32, height: u32) -> u16 {
    if width == 0 || height == 0 {
        return 625;
    }
    let ratio = (height as f32 / width as f32).clamp(0.50, 0.78);
    (ratio * 1000.0).round() as u16
}

fn query_window_pid(hwnd: isize) -> u32 {
    if !is_live_window(hwnd) {
        return 0;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
    }
    pid
}

fn is_live_window_matching_pid(hwnd: isize, expected_pid: u32) -> bool {
    let live_pid = query_window_pid(hwnd);
    if live_pid == 0 {
        return false;
    }
    expected_pid == 0 || live_pid == expected_pid
}

#[derive(Clone, Debug)]
pub(crate) struct CachedWindowPreview {
    pub(crate) image: RgbaImage,
    pub(crate) aspect_ratio_milli: u16,
    pub(crate) pid: u32,
    pub(crate) seq: u64,
}

#[derive(Default)]
struct PreviewCacheInner {
    entries: HashMap<isize, CachedWindowPreview>,
    next_seq: u64,
}

/// Thread-safe bounded LRU-48 cache holding downscaled RGBA8 last-live frames keyed by `HWND`.
#[derive(Default)]
pub(crate) struct WindowPreviewCache {
    inner: Mutex<PreviewCacheInner>,
}

impl WindowPreviewCache {
    pub(crate) fn store_rgba(&self, hwnd: isize, pid: u32, image: RgbaImage) {
        if hwnd == 0 || image.width == 0 || image.height == 0 {
            return;
        }
        let resolved_pid = if pid != 0 { pid } else { query_window_pid(hwnd) };
        let aspect_ratio_milli = compute_clamped_aspect_ratio_milli(image.width, image.height);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.next_seq = inner.next_seq.wrapping_add(1);
        let seq = inner.next_seq;
        inner.entries.insert(
            hwnd,
            CachedWindowPreview {
                image,
                aspect_ratio_milli,
                pid: resolved_pid,
                seq,
            },
        );
        while inner.entries.len() > MAX_PREVIEW_CACHE_ENTRIES {
            let oldest_key = inner
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.seq)
                .map(|(&k, _)| k);
            let Some(victim) = oldest_key else {
                break;
            };
            inner.entries.remove(&victim);
        }
    }

    pub(crate) fn store_bgra_snapshot(
        &self,
        hwnd: isize,
        snap: &WindowBgraSnapshot,
    ) -> Option<RgbaImage> {
        if hwnd == 0 || window_snapshot_body_is_dead(snap.width, snap.height, snap.w_px, &snap.bgra)
        {
            return None;
        }
        let (w, h, rgba) =
            downscale_bgra_to_rgba_thumbnail(snap, WINDOW_FAN_THUMB_MAX_W, WINDOW_FAN_THUMB_MAX_H)?;
        let img = RgbaImage::new(w, h, rgba)?;
        self.store_rgba(hwnd, snap.pid, img.clone());
        Some(img)
    }

    pub(crate) fn peek(&self, hwnd: isize) -> Option<CachedWindowPreview> {
        self.peek_with(hwnd, is_live_window_matching_pid)
    }

    pub(crate) fn peek_with<F>(&self, hwnd: isize, is_alive: F) -> Option<CachedWindowPreview>
    where
        F: Fn(isize, u32) -> bool,
    {
        if hwnd == 0 {
            return None;
        }
        let expected_pid = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.entries.get_key_value(&hwnd).map(|(_, e)| e.pid)?
        };
        if !is_alive(hwnd, expected_pid) {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner
                .entries
                .get_key_value(&hwnd)
                .is_some_and(|(_, e)| e.pid == expected_pid)
            {
                inner.entries.remove(&hwnd);
            }
            return None;
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let next_seq = inner.next_seq.wrapping_add(1);
        inner.next_seq = next_seq;
        let entry = inner.entries.get_mut(&hwnd)?;
        entry.seq = next_seq;
        Some(entry.clone())
    }

    pub(crate) fn prune_dead(&self) {
        self.prune_dead_with(is_live_window_matching_pid);
    }

    pub(crate) fn prune_dead_with<F>(&self, is_alive: F)
    where
        F: Fn(isize, u32) -> bool,
    {
        let snapshot_keys: Vec<(isize, u32)> = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .entries
                .iter()
                .map(|(&hwnd, entry)| (hwnd, entry.pid))
                .collect()
        };
        let dead_keys: Vec<(isize, u32)> = snapshot_keys
            .into_iter()
            .filter(|&(hwnd, pid)| !is_alive(hwnd, pid))
            .collect();
        if dead_keys.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for (hwnd, pid) in dead_keys {
            if inner
                .entries
                .get_key_value(&hwnd)
                .is_some_and(|(_, entry)| entry.pid == pid)
            {
                inner.entries.remove(&hwnd);
            }
        }
    }
}

/// Captures a live, non-minimized window via official `Windows.Graphics.Capture` first (falling
/// back to `PrintWindow`/GDI only when UIPI or protected surfaces block WGC), rejects dead/blank
/// frames, and updates `cache` strictly on valid frames.
pub(crate) fn capture_window_fan_thumbnail_wgc_first(
    hwnd: isize,
    shared_d3d: Option<&ID3D11Device>,
    cache: &WindowPreviewCache,
) -> Option<RgbaImage> {
    if hwnd == 0 || !is_live_window(hwnd) || unsafe { IsIconic(HWND(hwnd as *mut c_void)) }.as_bool()
    {
        return None;
    }
    let wgc_snap = capture_single_bgra_frame_with_device(hwnd, shared_d3d, WGC_SINGLE_FRAME_TIMEOUT)
        .filter(|s| !window_snapshot_body_is_dead(s.width, s.height, s.w_px, &s.bgra));
    if let Some(snap) = wgc_snap
        && let Some(img) = cache.store_bgra_snapshot(hwnd, &snap)
    {
        return Some(img);
    }
    let fallback_snap = capture_window_bgra(hwnd)
        .filter(|s| !window_snapshot_body_is_dead(s.width, s.height, s.w_px, &s.bgra))?;
    cache.store_bgra_snapshot(hwnd, &fallback_snap)
}

struct BackgroundCaptureState {
    queue: VecDeque<isize>,
    last_captured_ms: HashMap<isize, u64>,
    worker_running: bool,
    epoch: Instant,
    shared_d3d: Option<ID3D11Device>,
}

impl Default for BackgroundCaptureState {
    fn default() -> Self {
        Self {
            queue: VecDeque::with_capacity(BACKGROUND_CAPTURE_QUEUE_CAP),
            last_captured_ms: HashMap::new(),
            worker_running: false,
            epoch: Instant::now(),
            shared_d3d: None,
        }
    }
}

/// Non-blocking throttled background WGC capturer keeping `WindowPreviewCache` warm regardless of
/// Genie animation suppression or Reduce Motion settings.
#[derive(Default)]
pub(crate) struct WindowPreviewBackgroundCapturer {
    state: Arc<Mutex<BackgroundCaptureState>>,
}

impl WindowPreviewBackgroundCapturer {
    pub(crate) fn schedule(&self, hwnd: isize, cache: &Arc<WindowPreviewCache>) {
        if hwnd == 0 {
            return;
        }
        let start_worker = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let now_ms = st.epoch.elapsed().as_millis() as u64;
            if st
                .last_captured_ms
                .get_key_value(&hwnd)
                .is_some_and(|(_, &prev)| now_ms.saturating_sub(prev) < BACKGROUND_CAPTURE_THROTTLE_MS)
            {
                return;
            }
            if !st.queue.contains(&hwnd) {
                if st.queue.len() >= BACKGROUND_CAPTURE_QUEUE_CAP {
                    st.queue.pop_front();
                }
                st.queue.push_back(hwnd);
            }
            if st.last_captured_ms.len() > 128 {
                let cutoff = now_ms.saturating_sub(BACKGROUND_CAPTURE_THROTTLE_MS * 4);
                st.last_captured_ms.retain(|_, &mut ts| ts >= cutoff);
            }
            if st.worker_running {
                false
            } else {
                st.worker_running = true;
                true
            }
        };
        if !start_worker {
            return;
        }
        let state_arc = Arc::clone(&self.state);
        let cache_arc = Arc::clone(cache);
        crate::os_services::thread_pool::submit_mta(move || {
            run_background_capture_worker(state_arc, cache_arc);
        });
    }
}

fn run_background_capture_worker(
    state_arc: Arc<Mutex<BackgroundCaptureState>>,
    cache: Arc<WindowPreviewCache>,
) {
    struct ResetWorker(Arc<Mutex<BackgroundCaptureState>>);
    impl Drop for ResetWorker {
        fn drop(&mut self) {
            let mut st = self.0.lock().unwrap_or_else(|e| e.into_inner());
            st.worker_running = false;
        }
    }
    let _reset = ResetWorker(Arc::clone(&state_arc));
    let mut shared_d3d = {
        let st = state_arc.lock().unwrap_or_else(|e| e.into_inner());
        st.shared_d3d.clone()
    };
    let device_alive = shared_d3d
        .as_ref()
        .is_some_and(|dev| unsafe { dev.GetDeviceRemovedReason() }.is_ok());
    if !device_alive {
        shared_d3d = create_shared_wgc_d3d11_device().ok();
        let mut st = state_arc.lock().unwrap_or_else(|e| e.into_inner());
        st.shared_d3d = shared_d3d.clone();
    }

    loop {
        let next_hwnd = {
            let mut st = state_arc.lock().unwrap_or_else(|e| e.into_inner());
            let now_ms = st.epoch.elapsed().as_millis() as u64;
            let mut chosen = None;
            while let Some(hwnd) = st.queue.pop_front() {
                if st
                    .last_captured_ms
                    .get_key_value(&hwnd)
                    .is_some_and(|(_, &prev)| {
                        now_ms.saturating_sub(prev) < BACKGROUND_CAPTURE_THROTTLE_MS
                    })
                {
                    continue;
                }
                st.last_captured_ms.insert(hwnd, now_ms);
                chosen = Some(hwnd);
                break;
            }
            chosen
        };
        let Some(hwnd) = next_hwnd else {
            return;
        };
        let _ = capture_window_fan_thumbnail_wgc_first(hwnd, shared_d3d.as_ref(), &cache);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_img(w: u32, h: u32, r: u8) -> RgbaImage {
        let px = [r, 140, 210, 255].repeat((w * h) as usize);
        RgbaImage::new(w, h, px).expect("rgba")
    }

    #[test]
    fn lru_48_evicts_oldest_and_peek_updates_recency() {
        let cache = WindowPreviewCache::default();
        for i in 1..=48isize {
            cache.store_rgba(i, 100 + i as u32, synthetic_img(320, 200, (i % 200) as u8));
        }
        assert!(cache.peek_with(1, |_, _| true).is_some());
        cache.store_rgba(49, 149, synthetic_img(320, 200, 99));
        assert!(cache.peek_with(1, |_, _| true).is_some());
        assert!(cache.peek_with(2, |_, _| true).is_none());
        assert!(cache.peek_with(49, |_, _| true).is_some());
    }

    #[test]
    fn peek_and_prune_invalidate_dead_or_recycled_pid() {
        let cache = WindowPreviewCache::default();
        cache.store_rgba(0x101, 4001, synthetic_img(200, 100, 80));
        cache.store_rgba(0x202, 4002, synthetic_img(200, 100, 90));
        assert!(cache.peek_with(0x101, |h, pid| h == 0x101 && pid == 4001).is_some());
        assert!(cache.peek_with(0x101, |_, pid| pid == 9999).is_none());
        assert!(cache.peek_with(0x101, |_, _| true).is_none());
        cache.prune_dead_with(|h, _| h != 0x202);
        assert!(cache.peek_with(0x202, |_, _| true).is_none());
    }

    #[test]
    fn store_bgra_rejects_dead_frame_and_preserves_last_good_frame() {
        let cache = WindowPreviewCache::default();
        let good = WindowBgraSnapshot {
            bgra: [40u8, 120, 200, 255].repeat(320 * 200),
            width: 320,
            height: 200,
            x_px: 0,
            y_px: 0,
            w_px: 320,
            h_px: 200,
            normal_rect_px: None,
            pid: 555,
            is_maximized: false,
            seq: 1,
        };
        assert!(cache.store_bgra_snapshot(0x303, &good).is_some());
        let dead = WindowBgraSnapshot {
            bgra: vec![0u8; 320 * 200 * 4],
            ..good
        };
        assert!(cache.store_bgra_snapshot(0x303, &dead).is_none());
        let cached = cache.peek_with(0x303, |_, _| true).expect("preserved");
        assert_eq!(cached.aspect_ratio_milli, 625);
    }

    #[test]
    fn aspect_ratio_milli_clamps_to_card_bounds() {
        assert_eq!(compute_clamped_aspect_ratio_milli(1000, 200), 500);
        assert_eq!(compute_clamped_aspect_ratio_milli(1000, 1000), 780);
        assert_eq!(compute_clamped_aspect_ratio_milli(1600, 1000), 625);
    }
}

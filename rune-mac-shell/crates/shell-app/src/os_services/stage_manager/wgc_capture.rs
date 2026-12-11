//! Zero-border WGC capture pool, `512x384` mipmapped BGRA targets, and three-tier throttling.
//!
//! - `T3` (WGC `FrameArrived`) only invokes `bus.mark_wgc_slot_dirty(slot_idx)` via atomic `u64`
//!   bitmask with zero mutexes and zero `ID3D11DeviceContext` calls.
//! - `T4` (`drain_dirty_slots`) enforces the 3-tier throttle intervals (`33.3 ms` hovered 30fps /
//!   `500 ms` visible sidebar 2fps / frozen), crops DWM invisible drop-shadow margins via
//!   `visible_crop_for_hwnd`, blits into `512x384` hardware-mipmapped textures, and calls
//!   `context.GenerateMips` strictly on `T4`.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::time::{Duration, Instant};

use shell_win32::capture_window_bgra;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIEWPORT, ID3D11RenderTargetView, ID3D11ShaderResourceView,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::UI::WindowsAndMessaging::IsIconic;

use super::super::live_window_capture::{LiveWindowCapture, check_frame_has_visible_content};
use super::bus::{BusEvent, LockFreeShellBus};
use super::overlay_scene::{CropUniforms, StageGpuShared, pod_as_bytes, upload_dynamic_bytes};

/// Target thumbnail mip0 width (`512 px`).
pub(super) const STAGE_THUMB_W: u32 = 512;
/// Target thumbnail mip0 height (`384 px`).
pub(super) const STAGE_THUMB_H: u32 = 384;
/// Maximum long edge (`2560 px`) for `1:1` native flight textures (`MipLevels = 1`).
pub const STAGE_FULL_RES_MAX_EDGE_PX: u32 = 2560;
/// Maximum concurrent hardware WGC capture slots mapped to the `AtomicU64` dirty bitmask.
pub(super) const STAGE_WGC_MAX_SLOTS: usize = 64;
/// Hard ceiling on simultaneously active live WGC capture sessions across all screens.
pub(super) const STAGE_MAX_LIVE_WGC_SESSIONS: usize = 6;
/// Maximum new WGC streams started within a single `T4` frame to keep startup snappy.
const STAGE_MAX_NEW_STREAMS_PER_TICK: usize = 2;

/// Selects whether sidebar cards or flight canvas should bind `512x384` mipmapped vs `1:1` native texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageTextureBindingKind {
    SidebarMip512,
    FlightFullRes1To1,
}

/// Computes native-aspect `1:1` flight texture resolution clamped to `STAGE_FULL_RES_MAX_EDGE_PX`.
pub fn compute_full_res_target_size(src_w: u32, src_h: u32) -> (u32, u32) {
    let w = src_w.max(1);
    let h = src_h.max(1);
    let long = w.max(h);
    if long <= STAGE_FULL_RES_MAX_EDGE_PX {
        return (w, h);
    }
    let scale = STAGE_FULL_RES_MAX_EDGE_PX as f32 / long as f32;
    (
        ((w as f32) * scale)
            .round()
            .clamp(1.0, STAGE_FULL_RES_MAX_EDGE_PX as f32) as u32,
        ((h as f32) * scale)
            .round()
            .clamp(1.0, STAGE_FULL_RES_MAX_EDGE_PX as f32) as u32,
    )
}

/// Enforces dual-tier texture routing: flight canvas binds `1:1` `full_res_tex` whenever present,
/// while compact sidebar slots always bind mipmapped `512x384` textures.
#[inline]
pub fn select_stage_texture_tier(
    is_flight_canvas: bool,
    has_full_res: bool,
    has_mip_512: bool,
) -> Option<StageTextureBindingKind> {
    if is_flight_canvas {
        if has_full_res {
            Some(StageTextureBindingKind::FlightFullRes1To1)
        } else if has_mip_512 {
            Some(StageTextureBindingKind::SidebarMip512)
        } else {
            None
        }
    } else if has_mip_512 {
        Some(StageTextureBindingKind::SidebarMip512)
    } else {
        None
    }
}

/// Three-tier refresh budget assigned per tracked window every layout pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WgcThrottleTier {
    /// Window belongs to currently hovered sidebar group (or active flight): `30 fps` (`33.3 ms`).
    HoveredActive,
    /// Window is visible in a non-hovered resting sidebar group: `2 fps` (`500 ms`).
    VisibleSidebar,
    /// Off-screen, cloaked/idle, or overflow slot: skip live WGC blit and retain last frozen texture.
    Frozen,
}

impl WgcThrottleTier {
    #[inline]
    pub(super) fn min_interval(self) -> Option<Duration> {
        match self {
            Self::HoveredActive => Some(Duration::from_micros(33_333)),
            Self::VisibleSidebar => Some(Duration::from_millis(500)),
            Self::Frozen => None,
        }
    }
}

struct CaptureSlotEntry {
    hwnd: isize,
    slot_idx: u8,
    tier: WgcThrottleTier,
    keep_full_res: bool,
    capture: Option<LiveWindowCapture>,
    _tex_512: ID3D11Texture2D,
    rtv_512: ID3D11RenderTargetView,
    srv_512: ID3D11ShaderResourceView,
    full_res_tex: Option<ID3D11Texture2D>,
    full_res_rtv: Option<ID3D11RenderTargetView>,
    full_res_srv: Option<ID3D11ShaderResourceView>,
    full_res_size: (u32, u32),
    has_frame: bool,
    has_full_res: bool,
    frozen: bool,
    verify_post_cloak: bool,
    verify_post_restore: bool,
    pending_dirty: bool,
    last_blit_at: Option<Instant>,
    last_attempt_at: Option<Instant>,
    last_valid_frame_at: Option<Instant>,
}

impl CaptureSlotEntry {
    fn clear_full_res(&mut self) {
        self.full_res_tex = None;
        self.full_res_rtv = None;
        self.full_res_srv = None;
        self.full_res_size = (0, 0);
        self.has_full_res = false;
    }
}

/// Validates that a BGRA thumbnail capture contains real window contents inside `[15%..85%] × [20%..88%]`
/// (`16×16` grid) rather than an all-black/transparent frame produced during minimize or DWM border crop.
pub fn is_valid_non_black_capture(bgra: &[u8], width: u32, height: u32) -> bool {
    if width < 16 || height < 16 || bgra.len() < (width as usize) * (height as usize) * 4 {
        return false;
    }
    let w = width as usize;
    let h = height as usize;
    let mut dead_black = 0u32;
    let mut min_lum = 255u32;
    let mut max_lum = 0u32;
    for gy in 0..16usize {
        let y = (h * (20 + gy * 68 / 15) / 100).min(h - 1);
        for gx in 0..16usize {
            let x = (w * (15 + gx * 70 / 15) / 100).min(w - 1);
            let off = (y * w + x) * 4;
            let b = u32::from(bgra[off]);
            let g = u32::from(bgra[off + 1]);
            let r = u32::from(bgra[off + 2]);
            let a = bgra[off + 3];
            let lum = (299 * r + 587 * g + 114 * b) / 1000;
            if a < 16 || lum <= 5 {
                dead_black += 1;
            }
            min_lum = min_lum.min(lum);
            max_lum = max_lum.max(lum);
        }
    }
    !(dead_black * 100 >= 256 * 94 && (max_lum - min_lum) <= 10)
}

fn is_hwnd_dwm_cloaked(hwnd: isize) -> bool {
    let mut cloaked_val: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(
            HWND(hwnd as *mut c_void),
            DWMWA_CLOAKED,
            (&mut cloaked_val as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked_val != 0
}

/// Manages up to `64` live WGC capture sessions mapped to `512x384` mipmapped GPU thumbnails.
pub(super) struct WgcCapturePool {
    bus: Arc<LockFreeShellBus>,
    slots: Vec<Option<CaptureSlotEntry>>,
    hwnd_to_slot: HashMap<isize, u8>,
}

impl WgcCapturePool {
    pub(super) fn new(bus: Arc<LockFreeShellBus>) -> Self {
        let mut slots = Vec::with_capacity(STAGE_WGC_MAX_SLOTS);
        for _ in 0..STAGE_WGC_MAX_SLOTS {
            slots.push(None);
        }
        Self { bus, slots, hwnd_to_slot: HashMap::new() }
    }

    /// Synchronizes desired managed window tiers, maintaining `512x384` mipmapped thumbnails
    /// plus `1:1` `full_res_tex` for active/flying/top-6 visible sidebar groups, and wiring WGC
    /// `GraphicsCaptureItem::Closed` directly to `BusEvent::WindowClosed(hwnd)`.
    pub(super) fn sync_desired_windows(
        &mut self,
        gpu: &StageGpuShared,
        desired: &HashMap<isize, WgcThrottleTier>,
        full_res_retain: &HashSet<isize>,
        now: Instant,
    ) {
        let dead: Vec<isize> = self
            .hwnd_to_slot
            .keys()
            .copied()
            .filter(|h| !desired.contains_key(h))
            .collect();
        for hwnd in dead {
            self.remove_window(hwnd);
        }

        for (&hwnd, &tier) in desired {
            let Some(slot_idx) = self.ensure_slot(gpu, hwnd, tier) else {
                continue;
            };
            let keep_full = full_res_retain.contains(&hwnd);
            if let Some(entry) = self.slots[slot_idx as usize].as_mut() {
                let prev_tier = entry.tier;
                entry.tier = tier;
                entry.keep_full_res = keep_full;
                if !keep_full && entry.has_full_res {
                    entry.clear_full_res();
                }
                if prev_tier == WgcThrottleTier::Frozen
                    && tier != WgcThrottleTier::Frozen
                    && entry.has_frame
                {
                    entry.pending_dirty = true;
                }
                if tier == WgcThrottleTier::Frozen
                    && entry.has_frame
                    && let Some(mut cap) = entry.capture.take()
                {
                    cap.close();
                }
            }
        }

        self.start_pending_streams(gpu, now);
    }

    fn ensure_slot(
        &mut self,
        gpu: &StageGpuShared,
        hwnd: isize,
        tier: WgcThrottleTier,
    ) -> Option<u8> {
        if let Some(&idx) = self.hwnd_to_slot.get(&hwnd) {
            return Some(idx);
        }
        let free_idx = self.slots.iter().position(Option::is_none)?;
        let idx = free_idx as u8;
        let (tex_512, rtv_512, srv_512) = create_512_mipmap_target(gpu).ok()?;
        self.slots[free_idx] = Some(CaptureSlotEntry {
            hwnd,
            slot_idx: idx,
            tier,
            keep_full_res: true,
            capture: None,
            _tex_512: tex_512,
            rtv_512,
            srv_512,
            full_res_tex: None,
            full_res_rtv: None,
            full_res_srv: None,
            full_res_size: (0, 0),
            has_frame: false,
            has_full_res: false,
            frozen: false,
            verify_post_cloak: false,
            verify_post_restore: false,
            pending_dirty: false,
            last_blit_at: None,
            last_attempt_at: None,
            last_valid_frame_at: None,
        });
        self.hwnd_to_slot.insert(hwnd, idx);
        Some(idx)
    }

    fn start_pending_streams(&mut self, gpu: &StageGpuShared, now: Instant) {
        let tier_rank = |t: WgcThrottleTier, has_frame: bool| -> u8 {
            match (t, has_frame) {
                (WgcThrottleTier::HoveredActive, _) => 0,
                (WgcThrottleTier::VisibleSidebar, false) => 1,
                (WgcThrottleTier::VisibleSidebar, true) => 2,
                (WgcThrottleTier::Frozen, false) => 3,
                (WgcThrottleTier::Frozen, true) => 4,
            }
        };

        let mut live_count = self.slots.iter().flatten().filter(|e| e.capture.is_some()).count();
        let mut candidates: Vec<(u8, u8)> = self
            .slots
            .iter()
            .flatten()
            .filter_map(|e| {
                let need_stream = !e.frozen && (e.tier != WgcThrottleTier::Frozen || !e.has_frame);
                let cooldown_ok = e
                    .last_attempt_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(2));
                if need_stream && e.capture.is_none() && cooldown_ok {
                    Some((tier_rank(e.tier, e.has_frame), e.slot_idx))
                } else {
                    None
                }
            })
            .collect();
        candidates.sort_by_key(|&(rank, idx)| (rank, idx));

        let mut started_this_tick = 0usize;
        for (cand_rank, slot_idx) in candidates {
            if started_this_tick >= STAGE_MAX_NEW_STREAMS_PER_TICK {
                break;
            }
            if live_count >= STAGE_MAX_LIVE_WGC_SESSIONS {
                let evict_idx = self
                    .slots
                    .iter()
                    .flatten()
                    .filter(|e| e.capture.is_some())
                    .map(|e| (tier_rank(e.tier, e.has_frame), e.slot_idx))
                    .filter(|&(rank, _)| rank > cand_rank)
                    .max_by_key(|&(rank, idx)| (rank, idx))
                    .map(|(_, idx)| idx);
                let Some(eidx) = evict_idx else {
                    break;
                };
                if let Some(evict_entry) = self.slots[eidx as usize].as_mut()
                    && let Some(mut cap) = evict_entry.capture.take()
                {
                    cap.close();
                    live_count = live_count.saturating_sub(1);
                }
            }

            let Some(entry) = self.slots[slot_idx as usize].as_mut() else {
                continue;
            };
            entry.last_attempt_at = Some(now);
            let hwnd = entry.hwnd;
            let bus_cb = Arc::clone(&self.bus);
            let wake = Arc::new(move || bus_cb.mark_wgc_slot_dirty(slot_idx));
            let bus_close = Arc::clone(&self.bus);
            let on_closed = Arc::new(move || bus_close.post(BusEvent::WindowClosed(hwnd)));
            if let Ok(cap) = LiveWindowCapture::start_with_callbacks(
                hwnd,
                Some(&gpu.device),
                Some(wake),
                Some(on_closed),
            ) {
                entry.capture = Some(cap);
                live_count += 1;
                started_this_tick += 1;
            }
        }
    }

    /// Consumes `bus.take_wgc_dirty_mask()`, enforces 3-tier throttling, updates `512x384` mips
    /// plus `1:1` `full_res_tex` for retained groups. Returns HWNDs that actually updated.
    pub(super) fn drain_dirty_slots(&mut self, gpu: &StageGpuShared, now: Instant) -> Vec<isize> {
        let mut mask = self.bus.take_wgc_dirty_mask();
        let mut updated_hwnds = Vec::new();

        for entry_opt in &mut self.slots {
            if let Some(entry) = entry_opt.as_mut() {
                let bit = 1u64 << entry.slot_idx;
                if (mask & bit) != 0 {
                    entry.pending_dirty = true;
                    mask &= !bit;
                }
                if !entry.pending_dirty {
                    continue;
                }
                let allow_blit = match entry.tier.min_interval() {
                    Some(interval) => entry
                        .last_blit_at
                        .is_none_or(|t| now.saturating_duration_since(t) >= interval),
                    None => !entry.has_frame || (entry.keep_full_res && !entry.has_full_res),
                };
                if !allow_blit {
                    continue;
                }
                if entry.frozen
                    || unsafe { IsIconic(HWND(entry.hwnd as *mut c_void)).as_bool() }
                    || is_hwnd_dwm_cloaked(entry.hwnd)
                {
                    entry.pending_dirty = false;
                    continue;
                }
                entry.pending_dirty = false;
                let Some(frame) = entry.capture.as_ref().and_then(|c| c.take_latest_frame()) else {
                    continue;
                };
                let Ok(src_tex) = frame.texture() else {
                    continue;
                };
                if entry.verify_post_cloak || entry.verify_post_restore {
                    let (cw, ch) = frame.content_size();
                    if !check_frame_has_visible_content(&gpu.device, &gpu.context, &src_tex, cw, ch)
                    {
                        if entry.verify_post_cloak {
                            entry.verify_post_cloak = false;
                            entry.frozen = true;
                            if let Some(mut cap) = entry.capture.take() {
                                cap.close();
                            }
                        }
                        continue;
                    }
                    entry.verify_post_cloak = false;
                    entry.verify_post_restore = false;
                }
                if blit_wgc_frame_dual_tier(gpu, entry, &frame, &src_tex) {
                    entry.has_frame = true;
                    entry.last_blit_at = Some(now);
                    entry.last_valid_frame_at = Some(now);
                    updated_hwnds.push(entry.hwnd);
                }
            }
        }
        updated_hwnds
    }

    /// Law 5 (Drag-Freeze Mode): pauses all active WGC capture streams immediately on `MOVESIZESTART`
    /// while retaining already-captured `tex_512` and `full_res_tex` surfaces in VRAM.
    pub(super) fn pause_for_drag(&mut self) {
        self.bus.set_wgc_drag_paused(true);
        for entry in self.slots.iter_mut().flatten() {
            entry.pending_dirty = false;
            if let Some(mut cap) = entry.capture.take() {
                cap.close();
            }
        }
    }

    /// Resumes WGC capture `250 ms` after `MOVESIZEEND`, queuing a single-frame thumbnail refresh
    /// for the dragged window.
    pub(super) fn resume_after_drag(&mut self, refresh_hwnd: Option<isize>) {
        self.bus.set_wgc_drag_paused(false);
        if let Some(hwnd) = refresh_hwnd
            && let Some(&idx) = self.hwnd_to_slot.get(&hwnd)
            && let Some(entry) = self.slots.get_mut(idx as usize).and_then(|s| s.as_mut())
        {
            entry.pending_dirty = true;
            entry.last_attempt_at = None;
        }
    }

    /// Returns `true` when `hwnd` already has a verified non-black `512x384` mipmapped thumbnail.
    #[inline]
    pub(super) fn has_valid_thumbnail(&self, hwnd: isize) -> bool {
        let Some(&idx) = self.hwnd_to_slot.get(&hwnd) else {
            return false;
        };
        self.slots
            .get(idx as usize)
            .and_then(|s| s.as_ref())
            .is_some_and(|e| e.has_frame)
    }

    /// Captures a fresh native-resolution `full_res_tex` + `512x384` mipmapped thumbnail right
    /// before Stage Manager cloaks `hwnd`, keeping flight expansion visuals razor sharp.
    pub(super) fn capture_fresh_before_cloak(&mut self, gpu: &StageGpuShared, hwnd: isize) -> bool {
        if hwnd == 0 || unsafe { IsIconic(HWND(hwnd as *mut c_void)).as_bool() } {
            return self.has_valid_thumbnail(hwnd);
        }
        if is_hwnd_dwm_cloaked(hwnd) {
            return self.has_valid_thumbnail(hwnd);
        }
        let Some(slot_idx) = self.ensure_slot(gpu, hwnd, WgcThrottleTier::Frozen) else {
            return false;
        };
        let Some(entry) = self.slots[slot_idx as usize].as_mut() else {
            return false;
        };
        entry.keep_full_res = true;

        if let Some(frame) = entry.capture.as_ref().and_then(|c| c.take_latest_frame())
            && let Ok(src_tex) = frame.texture()
        {
            let (cw, ch) = frame.content_size();
            if check_frame_has_visible_content(&gpu.device, &gpu.context, &src_tex, cw, ch)
                && blit_wgc_frame_dual_tier(gpu, entry, &frame, &src_tex)
            {
                let now = Instant::now();
                entry.has_frame = true;
                entry.last_blit_at = Some(now);
                entry.last_valid_frame_at = Some(now);
                return true;
            }
        }

        if let Some(snap) = capture_window_bgra(hwnd)
            && snap.width > 0
            && snap.height > 0
            && snap.bgra.len() >= (snap.width as usize) * (snap.height as usize) * 4
            && is_valid_non_black_capture(&snap.bgra, snap.width, snap.height)
            && upload_bgra_dual_tier(gpu, entry, &snap.bgra, snap.width, snap.height)
        {
            let now = Instant::now();
            entry.has_frame = true;
            entry.last_blit_at = Some(now);
            entry.last_valid_frame_at = Some(now);
            return true;
        }
        entry.has_frame
    }

    /// Backwards-compatible alias invoking [`Self::capture_fresh_before_cloak`].
    #[allow(dead_code)]
    pub(super) fn ensure_thumbnail_before_cloak(
        &mut self,
        gpu: &StageGpuShared,
        hwnd: isize,
    ) -> bool {
        if self.has_valid_thumbnail(hwnd)
            && self
                .hwnd_to_slot
                .get(&hwnd)
                .and_then(|&i| self.slots.get(i as usize).and_then(|s| s.as_ref()))
                .is_some_and(|e| e.has_full_res)
        {
            return true;
        }
        self.capture_fresh_before_cloak(gpu, hwnd)
    }

    /// Releases WGC stream, `tex_512`, and `full_res_tex` for a purged/dead window.
    pub(super) fn remove_window(&mut self, hwnd: isize) {
        if let Some(slot_idx) = self.hwnd_to_slot.remove(&hwnd)
            && let Some(mut entry) = self.slots[slot_idx as usize].take()
            && let Some(mut cap) = entry.capture.take()
        {
            cap.close();
        }
    }

    /// Marks a `LayeredAlpha`-cloaked window for blank-frame verification so DComp transparency
    /// never overwrites its cached sidebar thumbnail.
    pub(super) fn mark_post_cloak_verify(&mut self, hwnd: isize) {
        if let Some(&idx) = self.hwnd_to_slot.get(&hwnd)
            && let Some(entry) = self.slots.get_mut(idx as usize).and_then(|s| s.as_mut())
        {
            entry.verify_post_cloak = true;
        }
    }

    /// Freezes the current thumbnail before window minimization and tears down any live WGC session.
    pub(super) fn freeze_thumbnail(&mut self, hwnd: isize) {
        if let Some(&idx) = self.hwnd_to_slot.get(&hwnd)
            && let Some(entry) = self.slots.get_mut(idx as usize).and_then(|s| s.as_mut())
        {
            entry.frozen = true;
            entry.verify_post_cloak = false;
            entry.pending_dirty = false;
            if let Some(mut cap) = entry.capture.take() {
                cap.close();
            }
        }
    }

    /// Unfreezes `hwnd` once revealed back on stage so live WGC captures resume cleanly.
    pub(super) fn unfreeze_thumbnail(&mut self, hwnd: isize) {
        if let Some(&idx) = self.hwnd_to_slot.get(&hwnd)
            && let Some(entry) = self.slots.get_mut(idx as usize).and_then(|s| s.as_mut())
        {
            entry.frozen = false;
            entry.verify_post_cloak = false;
            entry.verify_post_restore = true;
            entry.pending_dirty = true;
        }
    }

    /// Returns `true` when `hwnd` received a fresh valid frame at or after `since`.
    #[allow(dead_code)]
    pub(super) fn has_fresh_frame_since(&self, hwnd: isize, since: Instant) -> bool {
        let Some(&idx) = self.hwnd_to_slot.get(&hwnd) else {
            return false;
        };
        self.slots
            .get(idx as usize)
            .and_then(|s| s.as_ref())
            .is_some_and(|e| e.last_valid_frame_at.is_some_and(|t| t >= since))
    }

    /// Returns the mipmapped `512x384` `ID3D11ShaderResourceView` for `hwnd` when at least one frame
    /// has been blitted (otherwise callers render a frosted glass + icon fallback card).
    #[inline]
    pub(super) fn thumbnail_srv(&self, hwnd: isize) -> Option<ID3D11ShaderResourceView> {
        let idx = *self.hwnd_to_slot.get(&hwnd)?;
        let entry = self.slots.get(idx as usize)?.as_ref()?;
        entry.has_frame.then(|| entry.srv_512.clone())
    }

    /// Returns the `1:1` native-resolution `full_res_tex` SRV for flight animations (`HandoffHold`
    /// & expansion/collapse), falling back to `srv_512` only until a pre-warmed native frame arrives.
    /// Returns `(srv, is_full_res)`.
    #[inline]
    pub(super) fn flight_srv(&self, hwnd: isize) -> Option<(ID3D11ShaderResourceView, bool)> {
        let idx = *self.hwnd_to_slot.get(&hwnd)?;
        let entry = self.slots.get(idx as usize)?.as_ref()?;
        match select_stage_texture_tier(true, entry.has_full_res, entry.has_frame) {
            Some(StageTextureBindingKind::FlightFullRes1To1) => {
                entry.full_res_srv.as_ref().map(|s| (s.clone(), true))
            }
            Some(StageTextureBindingKind::SidebarMip512) => Some((entry.srv_512.clone(), false)),
            None => None,
        }
    }

    /// Closes all active capture streams cleanly (safe during shutdown).
    pub(super) fn close_all(&mut self) {
        let mut cleared = HashSet::new();
        for entry_opt in &mut self.slots {
            if let Some(mut entry) = entry_opt.take() {
                cleared.insert(entry.hwnd);
                if let Some(mut cap) = entry.capture.take() {
                    cap.close();
                }
            }
        }
        self.hwnd_to_slot.clear();
    }
}

impl Drop for WgcCapturePool {
    fn drop(&mut self) {
        self.close_all();
    }
}

fn create_512_mipmap_target(
    gpu: &StageGpuShared,
) -> Result<(ID3D11Texture2D, ID3D11RenderTargetView, ID3D11ShaderResourceView), String> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: STAGE_THUMB_W,
        Height: STAGE_THUMB_H,
        MipLevels: 0, // full hardware mip chain down to 1x1
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
        ..Default::default()
    };
    let mut tex_opt = None;
    unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex_opt)) }
        .map_err(|e| format!("CreateTexture2D(512_mips): {e}"))?;
    let tex = tex_opt.ok_or_else(|| "null 512 texture".to_string())?;

    let mut rtv_opt = None;
    unsafe { gpu.device.CreateRenderTargetView(&tex, None, Some(&mut rtv_opt)) }
        .map_err(|e| format!("CreateRTV(512_mips): {e}"))?;
    let rtv = rtv_opt.ok_or_else(|| "null 512 rtv".to_string())?;

    let mut srv_opt = None;
    unsafe { gpu.device.CreateShaderResourceView(&tex, None, Some(&mut srv_opt)) }
        .map_err(|e| format!("CreateSRV(512_mips): {e}"))?;
    let srv = srv_opt.ok_or_else(|| "null 512 srv".to_string())?;
    Ok((tex, rtv, srv))
}

fn ensure_full_res_target(
    gpu: &StageGpuShared,
    entry: &mut CaptureSlotEntry,
    w: u32,
    h: u32,
) -> bool {
    if entry.full_res_size == (w, h)
        && entry.full_res_tex.is_some()
        && entry.full_res_rtv.is_some()
        && entry.full_res_srv.is_some()
    {
        return true;
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w.max(1),
        Height: h.max(1),
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        MiscFlags: 0,
        ..Default::default()
    };
    let mut tex_opt = None;
    if unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex_opt)) }.is_err() {
        return false;
    }
    let Some(tex) = tex_opt else { return false };
    let mut rtv_opt = None;
    if unsafe { gpu.device.CreateRenderTargetView(&tex, None, Some(&mut rtv_opt)) }.is_err() {
        return false;
    }
    let mut srv_opt = None;
    if unsafe { gpu.device.CreateShaderResourceView(&tex, None, Some(&mut srv_opt)) }.is_err() {
        return false;
    }
    let (Some(rtv), Some(srv)) = (rtv_opt, srv_opt) else {
        return false;
    };
    entry.full_res_tex = Some(tex);
    entry.full_res_rtv = Some(rtv);
    entry.full_res_srv = Some(srv);
    entry.full_res_size = (w, h);
    entry.has_full_res = false;
    true
}

fn blit_wgc_frame_dual_tier(
    gpu: &StageGpuShared,
    entry: &mut CaptureSlotEntry,
    frame: &super::super::live_window_capture::AcquiredWgcFrame,
    src_tex: &ID3D11Texture2D,
) -> bool {
    let mut src_desc = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        src_tex.GetDesc(&mut src_desc);
    }
    if src_desc.Width == 0 || src_desc.Height == 0 {
        return false;
    }

    let (cx, cy, vw, vh) = frame.visible_crop_for_hwnd(entry.hwnd).unwrap_or_else(|| {
        let (cw, ch) = frame.content_size();
        (0, 0, cw.min(src_desc.Width).max(1), ch.min(src_desc.Height).max(1))
    });
    let inv_w = 1.0 / (src_desc.Width as f32);
    let inv_h = 1.0 / (src_desc.Height as f32);
    let u0 = (cx as f32) * inv_w;
    let v0 = (cy as f32) * inv_h;
    let du = ((vw as f32) * inv_w).clamp(0.01, 1.0 - u0);
    let dv = ((vh as f32) * inv_h).clamp(0.01, 1.0 - v0);

    let mut src_srv_opt = None;
    if unsafe { gpu.device.CreateShaderResourceView(src_tex, None, Some(&mut src_srv_opt)) }.is_err()
    {
        return false;
    }
    let Some(src_srv) = src_srv_opt else {
        return false;
    };
    let ok_512 = blit_srv_to_target(
        gpu,
        &src_srv,
        [u0, v0, du, dv],
        STAGE_THUMB_W,
        STAGE_THUMB_H,
        &entry.rtv_512,
        Some(&entry.srv_512),
    );
    if !ok_512 {
        return false;
    }

    if entry.keep_full_res {
        let (fw, fh) = compute_full_res_target_size(vw, vh);
        if ensure_full_res_target(gpu, entry, fw, fh) {
            if fw == vw
                && fh == vh
                && src_desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM
                && cx.saturating_add(vw) <= src_desc.Width
                && cy.saturating_add(vh) <= src_desc.Height
                && let Some(ref dst_tex) = entry.full_res_tex
            {
                let src_box = D3D11_BOX {
                    left: cx,
                    top: cy,
                    front: 0,
                    right: cx + vw,
                    bottom: cy + vh,
                    back: 1,
                };
                unsafe {
                    gpu.context.CopySubresourceRegion(
                        dst_tex,
                        0,
                        0,
                        0,
                        0,
                        src_tex,
                        0,
                        Some(&src_box),
                    );
                }
                entry.has_full_res = true;
            } else if let Some(ref full_rtv) = entry.full_res_rtv
                && blit_srv_to_target(gpu, &src_srv, [u0, v0, du, dv], fw, fh, full_rtv, None)
            {
                entry.has_full_res = true;
            }
        }
    }
    true
}

fn upload_bgra_dual_tier(
    gpu: &StageGpuShared,
    entry: &mut CaptureSlotEntry,
    bgra: &[u8],
    width: u32,
    height: u32,
) -> bool {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: bgra.as_ptr().cast(),
        SysMemPitch: width.saturating_mul(4),
        SysMemSlicePitch: 0,
    };
    let mut tex_opt = None;
    if unsafe { gpu.device.CreateTexture2D(&desc, Some(&init), Some(&mut tex_opt)) }.is_err() {
        return false;
    }
    let Some(src_tex) = tex_opt else { return false };
    let mut srv_opt = None;
    if unsafe { gpu.device.CreateShaderResourceView(&src_tex, None, Some(&mut srv_opt)) }.is_err()
    {
        return false;
    }
    let Some(src_srv) = srv_opt else { return false };
    let ok_512 = blit_srv_to_target(
        gpu,
        &src_srv,
        [0.0, 0.0, 1.0, 1.0],
        STAGE_THUMB_W,
        STAGE_THUMB_H,
        &entry.rtv_512,
        Some(&entry.srv_512),
    );
    if !ok_512 {
        return false;
    }
    if entry.keep_full_res {
        let (fw, fh) = compute_full_res_target_size(width, height);
        if ensure_full_res_target(gpu, entry, fw, fh) {
            if fw == width
                && fh == height
                && let Some(ref dst_tex) = entry.full_res_tex
            {
                unsafe {
                    gpu.context.CopyResource(dst_tex, &src_tex);
                }
                entry.has_full_res = true;
            } else if let Some(ref full_rtv) = entry.full_res_rtv
                && blit_srv_to_target(gpu, &src_srv, [0.0, 0.0, 1.0, 1.0], fw, fh, full_rtv, None)
            {
                entry.has_full_res = true;
            }
        }
    }
    true
}

fn blit_srv_to_target(
    gpu: &StageGpuShared,
    src_srv: &ID3D11ShaderResourceView,
    uv_rect: [f32; 4],
    dst_w: u32,
    dst_h: u32,
    dst_rtv: &ID3D11RenderTargetView,
    dst_mip_srv: Option<&ID3D11ShaderResourceView>,
) -> bool {
    let vp = D3D11_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: dst_w as f32,
        Height: dst_h as f32,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    let crop = CropUniforms { uv_rect };

    unsafe {
        let ctx = &gpu.context;
        ctx.OMSetRenderTargets(Some(&[Some(dst_rtv.clone())]), None);
        ctx.RSSetViewports(Some(&[vp]));
        ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
        ctx.IASetInputLayout(None);
        ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
        ctx.VSSetShader(&gpu.shaders.blit_vs, None);
        ctx.PSSetShader(&gpu.shaders.blit_ps, None);
        upload_dynamic_bytes(ctx, &gpu.cb_blit, pod_as_bytes(&crop));
        ctx.VSSetConstantBuffers(0, Some(&[Some(gpu.cb_blit.clone())]));
        ctx.PSSetShaderResources(0, Some(&[Some(src_srv.clone())]));
        ctx.PSSetSamplers(0, Some(&[Some(gpu.linear_clamp_sampler.clone())]));
        ctx.Draw(4, 0);
        ctx.OMSetRenderTargets(None, None);
        ctx.PSSetShaderResources(0, Some(&[None]));
        if let Some(mip_srv) = dst_mip_srv {
            ctx.GenerateMips(mip_srv);
        }
    }
    true
}

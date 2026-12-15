//! Event-driven WinRT GSMTC (`GlobalSystemMediaTransportControlsSessionManager`) watcher and
//! asynchronous playback transport controls (with 300 ms post-action recalibration).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs, TimelinePropertiesChangedEventArgs,
};
use windows::Storage::Streams::{IRandomAccessStream, IRandomAccessStreamWithContentType};
use windows::core::Interface;

use super::super::MediaPlaybackSnapshot;
use super::super::raii_handles::is_process_shutting_down;
use super::super::thread_pool::{MtaComGuard, submit_mta};
use super::cover_palette::extract_soda_cover_palette;

/// Delay (ms) before re-reading GSMTC `GetCurrentSession` after a transport button click so
/// asynchronous music apps finish reporting their new track title and playback status.
pub const SMTC_POST_ACTION_RECALIBRATE_MS: u64 = 300;

/// One-shot retry delay (ms) when a player updates track metadata before its cover stream lands.
const SMTC_THUMBNAIL_RETRY_MS: u64 = 450;

/// Maximum edge dimension (in pixels) for decoded GSMTC album-art thumbnails.
const GSMTC_THUMBNAIL_MAX_DIM_PX: u32 = 256;

/// Normalized track key used to preserve transient cover thumbnails across Play/Pause events.
pub(crate) type TrackIdentity = (String, String, String, String);

/// Playback transport command dispatched asynchronously to the active GSMTC session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaTransportAction {
    TogglePlayPause,
    SkipNext,
    SkipPrevious,
}

/// Converts premultiplied RGBA8 pixels into straight-alpha RGBA8 in-place.
pub(crate) fn unpremultiply_rgba_in_place(rgba: &mut [u8]) {
    let (chunks, _) = rgba.as_chunks_mut::<4>();
    for px in chunks {
        let a = u32::from(px[3]);
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            let half = a / 2;
            px[0] = ((u32::from(px[0]) * 255 + half) / a).min(255) as u8;
            px[1] = ((u32::from(px[1]) * 255 + half) / a).min(255) as u8;
            px[2] = ((u32::from(px[2]) * 255 + half) / a).min(255) as u8;
        }
    }
}

/// Forces every pixel's alpha channel to `255` after decoding opaque pixel modes.
pub(crate) fn force_opaque_alpha_in_place(rgba: &mut [u8]) {
    let (chunks, _) = rgba.as_chunks_mut::<4>();
    for px in chunks {
        px[3] = 255;
    }
}

/// Decodes a GSMTC thumbnail stream into straight-alpha sRGB RGBA8 bytes, handling stream seeks,
/// EXIF orientation, opaque JPEGs, and ICC profile quirks cleanly on the MTA pool.
fn decode_winrt_stream_to_straight_rgba(
    stream: &IRandomAccessStreamWithContentType,
    max_dim: Option<u32>,
) -> Option<(u32, u32, Vec<u8>)> {
    let ras: IRandomAccessStream = stream.cast().ok()?;
    let _ = ras.Seek(0);
    let decoder = BitmapDecoder::CreateAsync(&ras).ok()?.join().ok()?;
    let src_w = decoder.PixelWidth().ok()?;
    let src_h = decoder.PixelHeight().ok()?;
    if src_w == 0 || src_h == 0 || src_w > 4096 || src_h > 4096 {
        return None;
    }

    let oriented_swapped = decoder
        .OrientedPixelWidth()
        .ok()
        .zip(decoder.OrientedPixelHeight().ok())
        .is_some_and(|(ow, oh)| ow == src_h && oh == src_w && src_w != src_h);

    let transform = BitmapTransform::new().ok()?;
    let (scaled_w, scaled_h) = if let Some(limit) = max_dim
        && limit > 0
        && src_w.max(src_h) > limit
    {
        let scale = limit as f32 / src_w.max(src_h) as f32;
        let w = ((src_w as f32 * scale).round() as u32).clamp(1, limit);
        let h = ((src_h as f32 * scale).round() as u32).clamp(1, limit);
        let _ = transform.SetScaledWidth(w);
        let _ = transform.SetScaledHeight(h);
        let _ = transform.SetInterpolationMode(BitmapInterpolationMode::Fant);
        (w, h)
    } else {
        (src_w, src_h)
    };

    let (oriented_w, oriented_h) = if oriented_swapped {
        (scaled_h, scaled_w)
    } else {
        (scaled_w, scaled_h)
    };
    let oriented_expected = (oriented_w as usize)
        .checked_mul(oriented_h as usize)
        .and_then(|n| n.checked_mul(4))?;
    let raw_expected = (scaled_w as usize)
        .checked_mul(scaled_h as usize)
        .and_then(|n| n.checked_mul(4))?;

    let try_decode = |alpha_mode: BitmapAlphaMode,
                      exif_mode: ExifOrientationMode,
                      color_mode: ColorManagementMode,
                      expected_len: usize|
     -> Option<Vec<u8>> {
        let provider = decoder
            .GetPixelDataTransformedAsync(
                BitmapPixelFormat::Rgba8,
                alpha_mode,
                &transform,
                exif_mode,
                color_mode,
            )
            .ok()?
            .join()
            .ok()?;
        let pixels = provider.DetachPixelData().ok()?.as_slice().to_vec();
        (pixels.len() == expected_len).then_some(pixels)
    };

    if let Some(pixels) = try_decode(
        BitmapAlphaMode::Straight,
        ExifOrientationMode::RespectExifOrientation,
        ColorManagementMode::ColorManageToSRgb,
        oriented_expected,
    ) {
        return Some((oriented_w, oriented_h, pixels));
    }

    if let Some(mut pixels) = try_decode(
        BitmapAlphaMode::Premultiplied,
        ExifOrientationMode::RespectExifOrientation,
        ColorManagementMode::ColorManageToSRgb,
        oriented_expected,
    ) {
        unpremultiply_rgba_in_place(&mut pixels);
        return Some((oriented_w, oriented_h, pixels));
    }

    if let Some(mut pixels) = try_decode(
        BitmapAlphaMode::Ignore,
        ExifOrientationMode::RespectExifOrientation,
        ColorManagementMode::DoNotColorManage,
        oriented_expected,
    ) {
        force_opaque_alpha_in_place(&mut pixels);
        return Some((oriented_w, oriented_h, pixels));
    }

    if let Some(mut pixels) = try_decode(
        BitmapAlphaMode::Ignore,
        ExifOrientationMode::IgnoreExifOrientation,
        ColorManagementMode::DoNotColorManage,
        raw_expected,
    ) {
        force_opaque_alpha_in_place(&mut pixels);
        return Some((scaled_w, scaled_h, pixels));
    }

    None
}

/// Preserves cached cover art across same-track Play/Pause updates and flags at most one delayed
/// retry when a newly started track reports metadata before its thumbnail stream is ready.
pub(crate) fn reconcile_media_thumbnail(
    snap: &mut MediaPlaybackSnapshot,
    last_track: &mut Option<TrackIdentity>,
    last_thumbnail: &mut Option<(u32, u32, Vec<u8>)>,
    retried_track: &mut Option<TrackIdentity>,
) -> bool {
    if !snap.active || snap.title.trim().is_empty() {
        *last_track = None;
        *last_thumbnail = None;
        *retried_track = None;
        return false;
    }

    let id: TrackIdentity = (
        snap.app_id.clone(),
        snap.title.clone(),
        snap.artist.clone(),
        snap.album.clone(),
    );

    if let Some((w, h, ref px)) = snap.thumbnail_rgba {
        if (snap.cover_bg_top.is_none() || snap.cover_bg_bottom.is_none())
            && let Some((top, bot)) = extract_soda_cover_palette(w, h, px)
        {
            snap.cover_bg_top = Some(top);
            snap.cover_bg_bottom = Some(bot);
        }
        *last_track = Some(id);
        *last_thumbnail = snap.thumbnail_rgba.clone();
        *retried_track = None;
        return false;
    }

    if last_track.as_ref() == Some(&id)
        && let Some((w, h, px)) = last_thumbnail
    {
        if (snap.cover_bg_top.is_none() || snap.cover_bg_bottom.is_none())
            && let Some((top, bot)) = extract_soda_cover_palette(*w, *h, px)
        {
            snap.cover_bg_top = Some(top);
            snap.cover_bg_bottom = Some(bot);
        }
        snap.thumbnail_rgba = Some((*w, *h, px.clone()));
        return false;
    }

    *last_track = Some(id.clone());
    *last_thumbnail = None;
    if retried_track.as_ref() != Some(&id) {
        *retried_track = Some(id);
        true
    } else {
        false
    }
}

fn read_session_snapshot_on_mta(
    session: &GlobalSystemMediaTransportControlsSession,
) -> MediaPlaybackSnapshot {
    let app_id = session
        .SourceAppUserModelId()
        .map(|s| s.to_string())
        .unwrap_or_default();

    let (is_playing, can_prev, can_next, can_toggle) = match session.GetPlaybackInfo() {
        Ok(info) => {
            let playing = info
                .PlaybackStatus()
                .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                .unwrap_or(false);
            let (prev, next, toggle) = info
                .Controls()
                .map(|c| {
                    let can_prev = c.IsPreviousEnabled().unwrap_or(false);
                    let can_next = c.IsNextEnabled().unwrap_or(false);
                    let can_toggle = c.IsPlayPauseToggleEnabled().unwrap_or(false)
                        || c.IsPlayEnabled().unwrap_or(false)
                        || c.IsPauseEnabled().unwrap_or(false);
                    (can_prev, can_next, can_toggle)
                })
                .unwrap_or((false, false, false));
            (playing, prev, next, toggle)
        }
        Err(_) => (false, false, false, false),
    };

    let (title, artist, album, thumbnail_rgba) = match session.TryGetMediaPropertiesAsync() {
        Ok(op) => match op.join() {
            Ok(props) => {
                let title = props.Title().map(|s| s.to_string()).unwrap_or_default();
                let artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
                let album = props
                    .AlbumTitle()
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let thumb = props
                    .Thumbnail()
                    .ok()
                    .and_then(|tref| tref.OpenReadAsync().ok())
                    .and_then(|open_op| open_op.join().ok())
                    .and_then(|stream| {
                        let decoded = decode_winrt_stream_to_straight_rgba(
                            &stream,
                            Some(GSMTC_THUMBNAIL_MAX_DIM_PX),
                        );
                        let _ = stream.Close();
                        decoded
                    });
                (title, artist, album, thumb)
            }
            Err(_) => (String::new(), String::new(), String::new(), None),
        },
        Err(_) => (String::new(), String::new(), String::new(), None),
    };

    let (cover_bg_top, cover_bg_bottom) = thumbnail_rgba
        .as_ref()
        .and_then(|(w, h, px)| extract_soda_cover_palette(*w, *h, px))
        .map_or((None, None), |(t, b)| (Some(t), Some(b)));
    let (timeline_position_ms, timeline_duration_ms, timeline_updated_unix_ms) =
        read_session_timeline_ms(session);

    MediaPlaybackSnapshot {
        active: true,
        is_playing,
        title,
        artist,
        album,
        app_id,
        can_prev,
        can_next,
        can_toggle,
        thumbnail_rgba,
        cover_bg_top,
        cover_bg_bottom,
        timeline_position_ms,
        timeline_duration_ms,
        timeline_updated_unix_ms,
    }
}

fn read_session_timeline_ms(session: &GlobalSystemMediaTransportControlsSession) -> (u64, u64, i64) {
    let Ok(tl) = session.GetTimelineProperties() else {
        return (0, 0, 0);
    };
    let start_ticks = tl.StartTime().map(|t| t.Duration).unwrap_or(0);
    let end_ticks = tl.EndTime().map(|t| t.Duration).unwrap_or(0);
    let pos_ticks = tl.Position().map(|t| t.Duration).unwrap_or(0);
    let dur_ms = (end_ticks.saturating_sub(start_ticks) / 10_000).max(0) as u64;
    if dur_ms == 0 {
        return (0, 0, 0);
    }
    let pos_ms = ((pos_ticks.saturating_sub(start_ticks) / 10_000).max(0) as u64).min(dur_ms);
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64);
    (pos_ms, dur_ms, now_ms)
}

struct ActiveMediaSessionBinding {
    session: GlobalSystemMediaTransportControlsSession,
    playback_token: Option<i64>,
    properties_token: Option<i64>,
    timeline_token: Option<i64>,
}

impl ActiveMediaSessionBinding {
    fn unregister(self) {
        if is_process_shutting_down() {
            return;
        }
        if let Some(tok) = self.playback_token {
            let _ = self.session.RemovePlaybackInfoChanged(tok);
        }
        if let Some(tok) = self.properties_token {
            let _ = self.session.RemoveMediaPropertiesChanged(tok);
        }
        if let Some(tok) = self.timeline_token {
            let _ = self.session.RemoveTimelinePropertiesChanged(tok);
        }
    }
}

#[derive(Default)]
struct MediaWatcherState {
    manager: Option<GlobalSystemMediaTransportControlsSessionManager>,
    manager_token: Option<i64>,
    current: Option<ActiveMediaSessionBinding>,
    last_track: Option<TrackIdentity>,
    last_thumbnail: Option<(u32, u32, Vec<u8>)>,
    retried_track: Option<TrackIdentity>,
}

struct MediaWatcherInner {
    stopped: Arc<AtomicBool>,
    rebind_gen: AtomicU64,
    emit: Arc<dyn Fn(MediaPlaybackSnapshot) + Send + Sync>,
    state: Mutex<MediaWatcherState>,
}

impl MediaWatcherInner {
    fn init_on_mta(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let Some(manager) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .ok()
            .and_then(|op| op.join().ok())
        else {
            if !self.stopped.load(Ordering::Acquire) {
                (self.emit)(MediaPlaybackSnapshot::default());
            }
            return;
        };

        let weak = Arc::downgrade(self);
        let handler = TypedEventHandler::<
            GlobalSystemMediaTransportControlsSessionManager,
            CurrentSessionChangedEventArgs,
        >::new(move |_sender, _args| {
            if let Some(inner) = weak.upgrade() {
                inner.schedule_rebind_current_session();
            }
            Ok(())
        });
        let manager_token = manager.CurrentSessionChanged(&handler).ok();

        let abandoned = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::Acquire) {
                Some((manager, manager_token))
            } else {
                guard.manager = Some(manager);
                guard.manager_token = manager_token;
                None
            }
        };
        if let Some((stale_mgr, stale_tok)) = abandoned {
            if let Some(tok) = stale_tok
                && !is_process_shutting_down()
            {
                let _ = stale_mgr.RemoveCurrentSessionChanged(tok);
            }
            return;
        }

        let generation = self.rebind_gen.load(Ordering::Acquire);
        self.rebind_current_session_on_mta(generation);
    }

    fn schedule_rebind_current_session(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let generation = self.rebind_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let inner = Arc::clone(self);
        submit_mta(move || {
            inner.rebind_current_session_on_mta(generation);
        });
    }

    fn schedule_snapshot_refresh(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let expected_gen = self.rebind_gen.load(Ordering::Acquire);
        let inner = Arc::clone(self);
        submit_mta(move || {
            if inner.stopped.load(Ordering::Acquire)
                || is_process_shutting_down()
                || inner.rebind_gen.load(Ordering::Acquire) != expected_gen
            {
                return;
            }
            let session = {
                let guard = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                guard.current.as_ref().map(|c| c.session.clone())
            };
            let snap = match session {
                Some(s) => read_session_snapshot_on_mta(&s),
                None => MediaPlaybackSnapshot::default(),
            };
            inner.emit_reconciled_snapshot(snap, expected_gen);
        });
    }

    fn emit_reconciled_snapshot(
        self: &Arc<Self>,
        mut snap: MediaPlaybackSnapshot,
        expected_gen: u64,
    ) {
        if self.stopped.load(Ordering::Acquire)
            || is_process_shutting_down()
            || self.rebind_gen.load(Ordering::Acquire) != expected_gen
        {
            return;
        }
        let needs_retry = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let st = &mut *guard;
            reconcile_media_thumbnail(
                &mut snap,
                &mut st.last_track,
                &mut st.last_thumbnail,
                &mut st.retried_track,
            )
        };
        if !self.stopped.load(Ordering::Acquire) {
            (self.emit)(snap);
        }
        if needs_retry {
            let inner = Arc::clone(self);
            submit_mta(move || {
                std::thread::sleep(Duration::from_millis(SMTC_THUMBNAIL_RETRY_MS));
                if inner.stopped.load(Ordering::Acquire)
                    || is_process_shutting_down()
                    || inner.rebind_gen.load(Ordering::Acquire) != expected_gen
                {
                    return;
                }
                let session = {
                    let guard = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.current.as_ref().map(|c| c.session.clone())
                };
                let retry_snap = match session {
                    Some(s) => read_session_snapshot_on_mta(&s),
                    None => MediaPlaybackSnapshot::default(),
                };
                inner.emit_reconciled_snapshot(retry_snap, expected_gen);
            });
        }
    }

    fn rebind_current_session_on_mta(self: &Arc<Self>, expected_gen: u64) {
        if self.stopped.load(Ordering::Acquire)
            || is_process_shutting_down()
            || self.rebind_gen.load(Ordering::Acquire) != expected_gen
        {
            return;
        }

        let (manager, prev_session) = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (guard.manager.clone(), guard.current.take())
        };
        if let Some(prev) = prev_session {
            prev.unregister();
        }
        let Some(manager) = manager else {
            return;
        };

        let Ok(session) = manager.GetCurrentSession() else {
            self.emit_reconciled_snapshot(MediaPlaybackSnapshot::default(), expected_gen);
            return;
        };

        let weak_play = Arc::downgrade(self);
        let playback_handler = TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            PlaybackInfoChangedEventArgs,
        >::new(move |_sender, _args| {
            if let Some(inner) = weak_play.upgrade() {
                inner.schedule_snapshot_refresh();
            }
            Ok(())
        });

        let weak_props = Arc::downgrade(self);
        let props_handler = TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            MediaPropertiesChangedEventArgs,
        >::new(move |_sender, _args| {
            if let Some(inner) = weak_props.upgrade() {
                inner.schedule_snapshot_refresh();
            }
            Ok(())
        });

        let weak_tl = Arc::downgrade(self);
        let timeline_handler = TypedEventHandler::<
            GlobalSystemMediaTransportControlsSession,
            TimelinePropertiesChangedEventArgs,
        >::new(move |_sender, _args| {
            if let Some(inner) = weak_tl.upgrade() {
                inner.schedule_snapshot_refresh();
            }
            Ok(())
        });

        let playback_token = session.PlaybackInfoChanged(&playback_handler).ok();
        let properties_token = session.MediaPropertiesChanged(&props_handler).ok();
        let timeline_token = session.TimelinePropertiesChanged(&timeline_handler).ok();
        let snap = read_session_snapshot_on_mta(&session);

        let binding = ActiveMediaSessionBinding {
            session,
            playback_token,
            properties_token,
            timeline_token,
        };
        let abandoned = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::Acquire)
                || self.rebind_gen.load(Ordering::Acquire) != expected_gen
            {
                Some(binding)
            } else {
                guard.current = Some(binding);
                None
            }
        };
        if let Some(stale) = abandoned {
            stale.unregister();
            return;
        }

        self.emit_reconciled_snapshot(snap, expected_gen);
    }

    fn dispatch_transport(self: &Arc<Self>, action: MediaTransportAction) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let inner = Arc::clone(self);
        submit_mta(move || {
            let _com = MtaComGuard::enter();
            let session = {
                let guard = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .current
                    .as_ref()
                    .map(|c| c.session.clone())
                    .or_else(|| {
                        guard
                            .manager
                            .as_ref()
                            .and_then(|m| m.GetCurrentSession().ok())
                    })
            };
            let session = match session {
                Some(s) => Some(s),
                None => GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                    .ok()
                    .and_then(|op| op.join().ok())
                    .and_then(|mgr| mgr.GetCurrentSession().ok()),
            };
            if let Some(s) = session {
                let _ = execute_media_transport_on_session(&s, action);
            }

            // Delayed 300ms secondary readback: media apps report updated track title and
            // PlaybackStatus asynchronously after TryTogglePlayPause/TrySkip*, so re-reading
            // GetCurrentSession eliminates UI state desynchronization.
            std::thread::sleep(Duration::from_millis(SMTC_POST_ACTION_RECALIBRATE_MS));
            if inner.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }
            let refreshed_session = {
                let guard = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .manager
                    .as_ref()
                    .and_then(|m| m.GetCurrentSession().ok())
                    .or_else(|| guard.current.as_ref().map(|c| c.session.clone()))
            }
            .or_else(|| {
                GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                    .ok()
                    .and_then(|op| op.join().ok())
                    .and_then(|mgr| mgr.GetCurrentSession().ok())
            });

            let snap = match refreshed_session {
                Some(s) => read_session_snapshot_on_mta(&s),
                None => MediaPlaybackSnapshot::default(),
            };
            let current_gen = inner.rebind_gen.load(Ordering::Acquire);
            inner.emit_reconciled_snapshot(snap, current_gen);
        });
    }

    fn teardown_on_mta(&self) {
        let (prev_session, manager, manager_token) = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                guard.current.take(),
                guard.manager.take(),
                guard.manager_token.take(),
            )
        };
        if let Some(prev) = prev_session {
            prev.unregister();
        }
        if let (Some(mgr), Some(tok)) = (manager, manager_token)
            && !is_process_shutting_down()
        {
            let _ = mgr.RemoveCurrentSessionChanged(tok);
        }
    }
}

fn execute_media_transport_on_session(
    session: &GlobalSystemMediaTransportControlsSession,
    action: MediaTransportAction,
) -> Result<bool, String> {
    if action == MediaTransportAction::TogglePlayPause {
        let (is_playing, toggle_enabled) = session
            .GetPlaybackInfo()
            .ok()
            .map(|info| {
                let playing = info
                    .PlaybackStatus()
                    .is_ok_and(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
                let tog = info
                    .Controls()
                    .ok()
                    .and_then(|c| c.IsPlayPauseToggleEnabled().ok())
                    .unwrap_or(false);
                (playing, tog)
            })
            .unwrap_or((false, false));
        if toggle_enabled
            && let Ok(op) = session.TryTogglePlayPauseAsync()
            && let Ok(true) = op.join()
        {
            return Ok(true);
        }
        let fallback_op = if is_playing {
            session.TryPauseAsync()
        } else {
            session.TryPlayAsync()
        }
        .map_err(|e| format!("GSMTC fallback Play/Pause failed: {e}"))?;
        return fallback_op
            .join()
            .map_err(|e| format!("GSMTC fallback Play/Pause join failed: {e}"));
    }
    let op = match action {
        MediaTransportAction::TogglePlayPause => unreachable!(),
        MediaTransportAction::SkipNext => session.TrySkipNextAsync(),
        MediaTransportAction::SkipPrevious => session.TrySkipPreviousAsync(),
    }
    .map_err(|e| format!("GSMTC {action:?} failed: {e}"))?;
    op.join()
        .map_err(|e| format!("GSMTC {action:?} join failed: {e}"))
}

/// Event-driven WinRT GSMTC watcher + non-blocking playback transport controller.
pub struct MediaWatcher {
    inner: Arc<MediaWatcherInner>,
}

impl MediaWatcher {
    /// Connects to `GlobalSystemMediaTransportControlsSessionManager` on the MTA pool, subscribes
    /// to `CurrentSessionChanged` / `PlaybackInfoChanged` / `MediaPropertiesChanged`, and emits
    /// the initial [`MediaPlaybackSnapshot`].
    pub fn start(emit: Arc<dyn Fn(MediaPlaybackSnapshot) + Send + Sync>) -> Self {
        let inner = Arc::new(MediaWatcherInner {
            stopped: Arc::new(AtomicBool::new(false)),
            rebind_gen: AtomicU64::new(0),
            emit,
            state: Mutex::new(MediaWatcherState::default()),
        });
        let init_inner = Arc::clone(&inner);
        submit_mta(move || {
            init_inner.init_on_mta();
        });
        Self { inner }
    }

    /// Asynchronously toggles play/pause on the active GSMTC session.
    pub fn toggle_play_pause(&self) {
        self.inner
            .dispatch_transport(MediaTransportAction::TogglePlayPause);
    }

    /// Asynchronously skips to the next track on the active GSMTC session.
    pub fn skip_next(&self) {
        self.inner.dispatch_transport(MediaTransportAction::SkipNext);
    }

    /// Asynchronously skips to the previous track on the active GSMTC session.
    pub fn skip_previous(&self) {
        self.inner
            .dispatch_transport(MediaTransportAction::SkipPrevious);
    }
}

impl Drop for MediaWatcher {
    fn drop(&mut self) {
        self.inner.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let inner = Arc::clone(&self.inner);
        submit_mta(move || {
            inner.teardown_on_mta();
        });
    }
}

/// Standalone asynchronous helper toggling play/pause on the active GSMTC session.
pub fn toggle_play_pause() {
    dispatch_standalone_media_action(MediaTransportAction::TogglePlayPause);
}

/// Standalone asynchronous helper skipping to the next track on the active GSMTC session.
pub fn skip_next() {
    dispatch_standalone_media_action(MediaTransportAction::SkipNext);
}

/// Standalone asynchronous helper skipping to the previous track on the active GSMTC session.
pub fn skip_previous() {
    dispatch_standalone_media_action(MediaTransportAction::SkipPrevious);
}

fn dispatch_standalone_media_action(action: MediaTransportAction) {
    submit_mta(move || {
        if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            && let Ok(mgr) = op.join()
            && let Ok(session) = mgr.GetCurrentSession()
        {
            let _ = execute_media_transport_on_session(&session, action);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_alpha_pixel_helpers_handle_premultiplied_and_opaque() {
        // Premultiplied pixels: (128, 64, 0, 128) -> (255, 128, 0, 128), plus transparent pixel.
        let mut rgba = vec![128, 64, 0, 128, 40, 50, 60, 0, 200, 100, 50, 255];
        unpremultiply_rgba_in_place(&mut rgba);
        assert_eq!(&rgba[0..4], &[255, 128, 0, 128]);
        assert_eq!(&rgba[4..8], &[0, 0, 0, 0]);
        assert_eq!(&rgba[8..12], &[200, 100, 50, 255]);

        let mut opaque = vec![12, 34, 56, 0, 78, 90, 123, 17];
        force_opaque_alpha_in_place(&mut opaque);
        assert_eq!(opaque, vec![12, 34, 56, 255, 78, 90, 123, 255]);
    }

    #[test]
    fn reconcile_media_thumbnail_preserves_cover_on_pause_and_retries_once_per_track() {
        let mut last_track = None;
        let mut last_thumb = None;
        let mut retried = None;
        let art_a = Some((2, 2, vec![255u8; 16]));

        let mut track_a = MediaPlaybackSnapshot {
            active: true,
            is_playing: true,
            title: "Song A".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            app_id: "player.exe".into(),
            thumbnail_rgba: art_a.clone(),
            ..MediaPlaybackSnapshot::default()
        };
        assert!(!reconcile_media_thumbnail(&mut track_a, &mut last_track, &mut last_thumb, &mut retried));
        assert_eq!(track_a.thumbnail_rgba, art_a);

        // Play -> Pause for the same track with missing thumbnail restores cached artwork cleanly.
        let mut pause_a = MediaPlaybackSnapshot {
            is_playing: false,
            thumbnail_rgba: None,
            ..track_a.clone()
        };
        assert!(!reconcile_media_thumbnail(&mut pause_a, &mut last_track, &mut last_thumb, &mut retried));
        assert_eq!(pause_a.thumbnail_rgba, art_a);

        // Switching to a new track with missing thumbnail clears stale art and arms one retry.
        let mut track_b = MediaPlaybackSnapshot {
            active: true,
            is_playing: true,
            title: "Song B".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            app_id: "player.exe".into(),
            thumbnail_rgba: None,
            ..MediaPlaybackSnapshot::default()
        };
        assert!(reconcile_media_thumbnail(&mut track_b, &mut last_track, &mut last_thumb, &mut retried));
        assert_eq!(track_b.thumbnail_rgba, None);

        // Second empty read for Song B must NOT loop another retry.
        assert!(!reconcile_media_thumbnail(&mut track_b, &mut last_track, &mut last_thumb, &mut retried));

        // Stopping playback clears track and cached artwork.
        let mut stopped = MediaPlaybackSnapshot::default();
        assert!(!reconcile_media_thumbnail(&mut stopped, &mut last_track, &mut last_thumb, &mut retried));
        assert!(last_track.is_none() && last_thumb.is_none() && retried.is_none());
    }
}

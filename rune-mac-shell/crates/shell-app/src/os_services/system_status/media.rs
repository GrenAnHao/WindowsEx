//! Event-driven WinRT GSMTC (`GlobalSystemMediaTransportControlsSessionManager`) watcher and
//! asynchronous playback transport controls (with 300 ms post-action recalibration).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs,
};

use super::super::MediaPlaybackSnapshot;
use super::super::app_discovery::decode_winrt_stream_to_rgba;
use super::super::raii_handles::is_process_shutting_down;
use super::super::thread_pool::{MtaComGuard, submit_mta};

/// Delay (ms) before re-reading GSMTC `GetCurrentSession` after a transport button click so
/// asynchronous music apps finish reporting their new track title and playback status.
pub const SMTC_POST_ACTION_RECALIBRATE_MS: u64 = 300;

/// Maximum edge dimension (in pixels) for decoded GSMTC album-art thumbnails.
const GSMTC_THUMBNAIL_MAX_DIM_PX: u32 = 128;

/// Playback transport command dispatched asynchronously to the active GSMTC session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaTransportAction {
    TogglePlayPause,
    SkipNext,
    SkipPrevious,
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
                        let decoded =
                            decode_winrt_stream_to_rgba(&stream, Some(GSMTC_THUMBNAIL_MAX_DIM_PX));
                        let _ = stream.Close();
                        decoded.map(|ic| (ic.width, ic.height, ic.pixels))
                    });
                (title, artist, album, thumb)
            }
            Err(_) => (String::new(), String::new(), String::new(), None),
        },
        Err(_) => (String::new(), String::new(), String::new(), None),
    };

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
    }
}

struct ActiveMediaSessionBinding {
    session: GlobalSystemMediaTransportControlsSession,
    playback_token: Option<i64>,
    properties_token: Option<i64>,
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
    }
}

#[derive(Default)]
struct MediaWatcherState {
    manager: Option<GlobalSystemMediaTransportControlsSessionManager>,
    manager_token: Option<i64>,
    current: Option<ActiveMediaSessionBinding>,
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
            if !inner.stopped.load(Ordering::Acquire) {
                (inner.emit)(snap);
            }
        });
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
            if !self.stopped.load(Ordering::Acquire) {
                (self.emit)(MediaPlaybackSnapshot::default());
            }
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

        let playback_token = session.PlaybackInfoChanged(&playback_handler).ok();
        let properties_token = session.MediaPropertiesChanged(&props_handler).ok();
        let snap = read_session_snapshot_on_mta(&session);

        let binding = ActiveMediaSessionBinding {
            session,
            playback_token,
            properties_token,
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

        if !self.stopped.load(Ordering::Acquire) {
            (self.emit)(snap);
        }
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
            if !inner.stopped.load(Ordering::Acquire) {
                (inner.emit)(snap);
            }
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
    let op = match action {
        MediaTransportAction::TogglePlayPause => session.TryTogglePlayPauseAsync(),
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

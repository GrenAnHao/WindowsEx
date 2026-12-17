use std::net::IpAddr;
use std::sync::Arc;

use rune_script::runtime::{Protocol, Vec as RuneVec, VmError, VmResult};
use rune_script::{ContextError, Module};
use ureq::http::Uri;

use crate::host::HostTelemetrySnapshot;
use crate::host::context::{read_bits, rune_str, to_vm_result, vec_push_val, with_exec_ctx};
use crate::host::net::is_ssrf_blocked_ip;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostAction {
    SetVolumePercent(u8),
    ToggleMute,
    MediaPlayPause,
    MediaNext,
    MediaPrev,
    OpenAllowedUri(String),
}

const ALLOWED_MS_SETTINGS: &[&str] = &[
    "ms-settings:windowsupdate", "ms-settings:network-wifi", "ms-settings:network-proxy",
    "ms-settings:bluetooth", "ms-settings:sound", "ms-settings:powersleep",
    "ms-settings:batterysaver", "ms-settings:display", "ms-settings:dateandtime",
    "ms-settings:notifications", "ms-settings:personalization", "ms-settings:developers",
    "ms-settings:appsfeatures",
];

/// Validates Deep-Link URIs strictly to safe external `https://` authorities and allowlisted `ms-settings:`.
pub fn is_allowed_deep_link(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() || t.len() > 512
        || t.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
    {
        return false;
    }
    if ALLOWED_MS_SETTINGS.iter().any(|s| t.eq_ignore_ascii_case(s)) { return true; }
    let Ok(uri) = t.parse::<Uri>() else { return false; };
    if !uri.scheme_str().is_some_and(|s| s.eq_ignore_ascii_case("https")) { return false; }
    let Some(auth) = uri.authority() else { return false; };
    if auth.as_str().contains('@') || t.contains("..") { return false; }
    let host = auth.host().trim_matches(['[', ']']).to_ascii_lowercase();
    !host.is_empty() && host != "localhost" && !host.ends_with(".localhost") && !host.ends_with(".local")
        && !host.parse::<IpAddr>().is_ok_and(is_ssrf_blocked_ip) && host.contains('.')
}

#[derive(Clone, rune_script::Any)]
#[rune(module = rune_script)]
struct AudioStatus {
    #[rune(get)]
    volume: i64,
    #[rune(get)]
    muted: bool,
}

#[derive(Clone, rune_script::Any)]
#[rune(module = rune_script)]
struct MediaNowPlaying(Arc<HostTelemetrySnapshot>);

fn rgb_rune_vec(rgb: [u8; 3]) -> VmResult<RuneVec> {
    to_vm_result((|| -> Result<RuneVec, VmError> {
        let mut v = RuneVec::with_capacity(3).map_err(|_| VmError::panic("alloc limit exceeded"))?;
        for c in rgb { vec_push_val(&mut v, i64::from(c))?; }
        Ok(v)
    })())
}

/// Installs `::host::audio`, `::host::media`, and `::host::actions` into a Rune context.
pub fn install_action_modules(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut audio = Module::with_crate_item("host", ["audio"])?;
    audio.ty::<AudioStatus>()?;
    audio.function("status", || -> VmResult<AudioStatus> {
        to_vm_result(with_exec_ctx(|h| {
            h.mark_read(read_bits::AUDIO);
            h.require_permission("audio.control").map_err(VmError::panic)?;
            Ok(AudioStatus { volume: h.telemetry.audio_volume_percent as i64, muted: h.telemetry.audio_muted })
        }).unwrap_or_else(|| Ok(AudioStatus { volume: 58, muted: false })))
    }).build()?;
    audio.function("set_volume", |pct: i64| -> VmResult<()> {
        to_vm_result(require_action("audio.control", |h| h.queue_action(HostAction::SetVolumePercent(pct.clamp(0, 100) as u8))))
    }).build()?;
    audio.function("toggle_mute", || -> VmResult<()> {
        to_vm_result(require_action("audio.control", |h| h.queue_action(HostAction::ToggleMute)))
    }).build()?;
    ctx.install(audio)?;

    let mut media = Module::with_crate_item("host", ["media"])?;
    media.ty::<MediaNowPlaying>()?;
    media.field_function(&Protocol::GET, "title", |this: &MediaNowPlaying| rune_str(&this.0.media_title))?;
    media.field_function(&Protocol::GET, "artist", |this: &MediaNowPlaying| rune_str(&this.0.media_artist))?;
    media.field_function(&Protocol::GET, "album", |this: &MediaNowPlaying| rune_str(&this.0.media_album))?;
    media.field_function(&Protocol::GET, "playing", |this: &MediaNowPlaying| this.0.media_playing)?;
    media.field_function(&Protocol::GET, "has_artwork", |this: &MediaNowPlaying| this.0.media_has_artwork)?;
    media.field_function(&Protocol::GET, "artwork_key", |this: &MediaNowPlaying| -> &'static str {
        if this.0.media_has_artwork { shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY } else { "" }
    })?;
    media.field_function(&Protocol::GET, "progress", |this: &MediaNowPlaying| this.0.media_progress_01)?;
    media.field_function(&Protocol::GET, "active", |this: &MediaNowPlaying| this.0.media_active)?;
    media.field_function(&Protocol::GET, "app_name", |this: &MediaNowPlaying| rune_str(&this.0.media_app_name))?;
    media.field_function(&Protocol::GET, "position_secs", |this: &MediaNowPlaying| this.0.media_position_secs as i64)?;
    media.field_function(&Protocol::GET, "duration_secs", |this: &MediaNowPlaying| this.0.media_duration_secs as i64)?;
    media.field_function(&Protocol::GET, "can_prev", |this: &MediaNowPlaying| this.0.media_can_prev)?;
    media.field_function(&Protocol::GET, "can_next", |this: &MediaNowPlaying| this.0.media_can_next)?;
    media.field_function(&Protocol::GET, "can_toggle", |this: &MediaNowPlaying| this.0.media_can_toggle)?;
    media.field_function(&Protocol::GET, "has_cover_bg", |this: &MediaNowPlaying| {
        this.0.media_bg_top.is_some() && this.0.media_bg_bottom.is_some()
    })?;
    media.field_function(&Protocol::GET, "bg_top", |this: &MediaNowPlaying| rgb_rune_vec(this.0.media_bg_top.unwrap_or([52, 54, 62])))?;
    media.field_function(&Protocol::GET, "bg_bottom", |this: &MediaNowPlaying| rgb_rune_vec(this.0.media_bg_bottom.unwrap_or([28, 30, 36])))?;
    media.function("now_playing", || -> VmResult<MediaNowPlaying> {
        to_vm_result(with_exec_ctx(|h| {
            h.mark_read(read_bits::MEDIA);
            h.require_permission("media.control").map_err(VmError::panic)?;
            Ok(MediaNowPlaying(Arc::clone(&h.telemetry)))
        }).unwrap_or_else(|| Ok(MediaNowPlaying(Arc::new(HostTelemetrySnapshot::default())))))
    }).build()?;
    media.function("play_pause", || -> VmResult<()> { to_vm_result(require_action("media.control", |h| h.queue_action(HostAction::MediaPlayPause))) }).build()?;
    media.function("next", || -> VmResult<()> { to_vm_result(require_action("media.control", |h| h.queue_action(HostAction::MediaNext))) }).build()?;
    media.function("prev", || -> VmResult<()> { to_vm_result(require_action("media.control", |h| h.queue_action(HostAction::MediaPrev))) }).build()?;
    ctx.install(media)?;

    let mut acts = Module::with_crate_item("host", ["actions"])?;
    acts.function("open_uri", |uri: &str| -> VmResult<bool> {
        let mut accepted = false;
        let res = require_action("deep_link", |h| {
            if is_allowed_deep_link(uri) {
                h.queue_action(HostAction::OpenAllowedUri(uri.trim().to_string()));
                accepted = true;
            } else {
                h.logs.push_warn("host.actions", format!("blocked disallowed URI `{uri}`"));
            }
        });
        to_vm_result(res.map(|()| accepted))
    }).build()?;
    ctx.install(acts)
}

fn require_action(perm: &str, f: impl FnOnce(&mut crate::host::HostExecContext)) -> Result<(), VmError> {
    if let Some(Err(err)) = with_exec_ctx(|h| h.require_permission(perm).map(|()| f(h))) {
        return Err(VmError::panic(err));
    }
    Ok(())
}

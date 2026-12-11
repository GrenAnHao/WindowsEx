use rune_script::runtime::{Object, VmError, VmResult};
use rune_script::{ContextError, Module, ToValue};

use crate::host::context::{HostExecSlot, current_exec_ctx};

/// Allowed non-admin OS action queued out of the Rune VM to `shell-app`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostAction {
    SetVolumePercent(u8),
    ToggleMute,
    MediaPlayPause,
    MediaNext,
    MediaPrev,
    OpenAllowedUri(String),
}

/// Validates Deep-Link URIs strictly to `https://` and allowlisted `ms-settings:` targets.
pub fn is_allowed_deep_link(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix("https://") {
        return !rest.is_empty() && !rest.starts_with('@') && !rest.contains("..");
    }
    matches!(
        trimmed,
        "ms-settings:windowsupdate"
            | "ms-settings:network-wifi"
            | "ms-settings:bluetooth"
            | "ms-settings:sound"
            | "ms-settings:powersleep"
            | "ms-settings:batterysaver"
            | "ms-settings:display"
            | "ms-settings:dateandtime"
            | "ms-settings:notifications"
            | "ms-settings:personalization"
    )
}

/// Installs `::host::audio`, `::host::media`, and `::host::actions` into a Rune context.
pub fn install_action_modules(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    install_audio_mod(ctx, exec_slot.clone())?;
    install_media_mod(ctx, exec_slot.clone())?;
    install_actions_mod(ctx, exec_slot)?;
    Ok(())
}

fn install_audio_mod(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["audio"])?;
    let c_get = exec_slot.clone();
    m.function("status", move || -> VmResult<Object> {
        let Some(host) = current_exec_ctx(&c_get) else {
            return VmResult::Ok(Object::new());
        };
        if let Err(err) = host.require_permission("audio.control") {
            return VmResult::Err(VmError::panic(err));
        }
        let mut obj = Object::new();
        let _ = obj.insert(
            "volume".try_into().unwrap(),
            (host.telemetry.audio_volume_percent as i64).to_value().unwrap(),
        );
        let _ = obj.insert(
            "muted".try_into().unwrap(),
            host.telemetry.audio_muted.to_value().unwrap(),
        );
        VmResult::Ok(obj)
    })
    .build()?;

    let c_set = exec_slot.clone();
    m.function("set_volume", move |percent: i64| -> VmResult<()> {
        let Some(host) = current_exec_ctx(&c_set) else {
            return VmResult::Ok(());
        };
        if let Err(err) = host.require_permission("audio.control") {
            return VmResult::Err(VmError::panic(err));
        }
        host.queue_action(HostAction::SetVolumePercent(percent.clamp(0, 100) as u8));
        VmResult::Ok(())
    })
    .build()?;

    m.function("toggle_mute", move || -> VmResult<()> {
        let Some(host) = current_exec_ctx(&exec_slot) else {
            return VmResult::Ok(());
        };
        if let Err(err) = host.require_permission("audio.control") {
            return VmResult::Err(VmError::panic(err));
        }
        host.queue_action(HostAction::ToggleMute);
        VmResult::Ok(())
    })
    .build()?;

    ctx.install(m)
}

fn install_media_mod(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["media"])?;
    let c_now = exec_slot.clone();
    m.function("now_playing", move || -> VmResult<Object> {
        let Some(host) = current_exec_ctx(&c_now) else {
            return VmResult::Ok(Object::new());
        };
        if let Err(err) = host.require_permission("media.control") {
            return VmResult::Err(VmError::panic(err));
        }
        let t = &host.telemetry;
        let mut obj = Object::new();
        let _ = obj.insert("title".try_into().unwrap(), t.media_title.as_str().to_value().unwrap());
        let _ = obj.insert("artist".try_into().unwrap(), t.media_artist.as_str().to_value().unwrap());
        let _ = obj.insert("album".try_into().unwrap(), t.media_album.as_str().to_value().unwrap());
        let _ = obj.insert("playing".try_into().unwrap(), t.media_playing.to_value().unwrap());
        let _ = obj.insert("progress".try_into().unwrap(), t.media_progress_01.to_value().unwrap());
        VmResult::Ok(obj)
    })
    .build()?;

    let c_pp = exec_slot.clone();
    m.function("play_pause", move || -> VmResult<()> {
        let Some(host) = current_exec_ctx(&c_pp) else {
            return VmResult::Ok(());
        };
        if let Err(err) = host.require_permission("media.control") {
            return VmResult::Err(VmError::panic(err));
        }
        host.queue_action(HostAction::MediaPlayPause);
        VmResult::Ok(())
    })
    .build()?;

    let c_next = exec_slot.clone();
    m.function("next", move || -> VmResult<()> {
        let Some(host) = current_exec_ctx(&c_next) else {
            return VmResult::Ok(());
        };
        if let Err(err) = host.require_permission("media.control") {
            return VmResult::Err(VmError::panic(err));
        }
        host.queue_action(HostAction::MediaNext);
        VmResult::Ok(())
    })
    .build()?;

    m.function("prev", move || -> VmResult<()> {
        let Some(host) = current_exec_ctx(&exec_slot) else {
            return VmResult::Ok(());
        };
        if let Err(err) = host.require_permission("media.control") {
            return VmResult::Err(VmError::panic(err));
        }
        host.queue_action(HostAction::MediaPrev);
        VmResult::Ok(())
    })
    .build()?;

    ctx.install(m)
}

fn install_actions_mod(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["actions"])?;
    m.function("open_uri", move |uri: &str| -> VmResult<bool> {
        let Some(host) = current_exec_ctx(&exec_slot) else {
            return VmResult::Ok(false);
        };
        if let Err(err) = host.require_permission("deep_link") {
            return VmResult::Err(VmError::panic(err));
        }
        if !is_allowed_deep_link(uri) {
            host.logs
                .push_warn("host.actions", format!("blocked disallowed URI `{uri}`"));
            return VmResult::Ok(false);
        }
        host.queue_action(HostAction::OpenAllowedUri(uri.trim().to_string()));
        VmResult::Ok(true)
    })
    .build()?;
    ctx.install(m)
}

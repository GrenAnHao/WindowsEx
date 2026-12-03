#![forbid(unsafe_code)]
//! Windows 11 Night Light (Blue Light Reduction) CloudStore binary reader/patcher backed purely
//! by safe `windows-registry` (zero `unsafe`, zero raw `Reg*W` APIs).
//!
//! # Registry Layout & Safety Contract
//! - Subkey (`HKCU`):
//!   `Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate`
//! - Value: `Data` (`REG_BINARY`)
//! - Offset `18`: `0x15` = On, `0x13` = Off.
//! - Toggling On: sets byte `18` to `0x15` and inserts `[0x10, 0x00]` at offset `23`.
//! - Toggling Off: verifies bytes `23..25 == [0x10, 0x00]`, sets byte `18` to `0x13`, and removes
//!   bytes `23..25`.
//! - Version counter: increments the first non-`0xFF` byte in `[10..15]` by `+1` so Windows
//!   immediately applies the new Night Light state.
//! - If any future Windows update changes the CloudStore binary layout, [`parse_night_light_enabled`]
//!   and [`patch_night_light_blob`] return `None` immediately without corrupting the registry, and
//!   callers cleanly hand off to `ms-settings:nightlight`.

use windows_registry::{CURRENT_USER, Type};

use super::thread_pool::submit_mta;

/// Registry subkey under `HKCU` holding the Windows Night Light CloudStore state blob.
pub const NIGHT_LIGHT_CLOUDSTORE_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate";
/// Binary value name inside [`NIGHT_LIGHT_CLOUDSTORE_SUBKEY`].
pub const NIGHT_LIGHT_VALUE_NAME: &str = "Data";

const MIN_BLOB_LEN: usize = 25;
const STATE_BYTE_OFFSET: usize = 18;
const STATE_ON: u8 = 0x15;
const STATE_OFF: u8 = 0x13;
const ON_MARKER_OFFSET: usize = 23;
const ON_MARKER_BYTES: [u8; 2] = [0x10, 0x00];
const VERSION_COUNTER_START: usize = 10;
const VERSION_COUNTER_END: usize = 15;

/// Validates the CloudStore Night Light header structure and decodes whether Night Light is
/// currently enabled (`Some(true)`), disabled (`Some(false)`), or unrecognized (`None`).
pub fn parse_night_light_enabled(data: &[u8]) -> Option<bool> {
    if data.len() < MIN_BLOB_LEN {
        return None;
    }
    // Validate known CloudStore header signature (`0x43, 0x42, 0x01, 0x00`) and version marker.
    if data[0] != 0x43 || data[1] != 0x42 || data[2] != 0x01 || data[3] != 0x00 {
        return None;
    }
    match data[STATE_BYTE_OFFSET] {
        STATE_ON => {
            // An enabled Night Light blob carries `[0x10, 0x00]` at offsets `23..25`.
            if data[ON_MARKER_OFFSET..ON_MARKER_OFFSET + 2] == ON_MARKER_BYTES {
                Some(true)
            } else {
                None
            }
        }
        STATE_OFF => Some(false),
        _ => None,
    }
}

/// Pure binary patcher switching a validated CloudStore Night Light blob to `target_on`.
///
/// Returns `None` if the blob layout is unrecognized, truncated, or already in `target_on`.
pub fn patch_night_light_blob(data: &[u8], target_on: bool) -> Option<Vec<u8>> {
    let currently_on = parse_night_light_enabled(data)?;
    if currently_on == target_on {
        return None;
    }

    let mut patched = data.to_vec();
    patched[STATE_BYTE_OFFSET] = if target_on { STATE_ON } else { STATE_OFF };
    if target_on {
        patched.splice(ON_MARKER_OFFSET..ON_MARKER_OFFSET, ON_MARKER_BYTES);
    } else {
        // Already validated above that `23..25 == [0x10, 0x00]`.
        patched.drain(ON_MARKER_OFFSET..ON_MARKER_OFFSET + 2);
    }

    // Bump the first non-0xFF counter byte in `[10..15]` so Windows Shell applies the state live.
    if let Some(counter) = patched[VERSION_COUNTER_START..VERSION_COUNTER_END]
        .iter_mut()
        .find(|b| **b != 0xFF)
    {
        *counter += 1;
    }

    Some(patched)
}

fn read_night_light_blob() -> Option<Vec<u8>> {
    let key = CURRENT_USER.open(NIGHT_LIGHT_CLOUDSTORE_SUBKEY).ok()?;
    let val = key.get_value(NIGHT_LIGHT_VALUE_NAME).ok()?;
    if val.ty() != Type::Bytes {
        return None;
    }
    Some(val.to_vec())
}

/// Reads the live Windows Night Light state from `HKCU` CloudStore (`None` if unavailable or
/// unrecognized layout).
pub fn read_night_light_enabled() -> Option<bool> {
    let blob = read_night_light_blob()?;
    parse_night_light_enabled(&blob)
}

/// Writes the requested Night Light state (`enable`) to `HKCU` CloudStore.
///
/// Returns `Some(enable)` on success (or if already in `enable`), or `None` if the registry key
/// is absent, write-protected, or has an unrecognized binary layout (signaling fallback to
/// `ms-settings:nightlight`).
pub fn set_night_light_enabled(enable: bool) -> Option<bool> {
    let blob = read_night_light_blob()?;
    let current = parse_night_light_enabled(&blob)?;
    if current == enable {
        return Some(enable);
    }
    let patched = patch_night_light_blob(&blob, enable)?;
    let key = CURRENT_USER
        .options()
        .read()
        .write()
        .open(NIGHT_LIGHT_CLOUDSTORE_SUBKEY)
        .ok()?;
    key.set_bytes(NIGHT_LIGHT_VALUE_NAME, Type::Bytes, &patched)
        .ok()?;
    Some(enable)
}

/// Toggles Night Light asynchronously on MTA and reconciles the real registry state afterwards.
///
/// If the CloudStore blob layout is unrecognized or inaccessible, opens `ms-settings:nightlight`
/// automatically instead of failing silently or panicking.
pub fn set_night_light_enabled_async(
    enable: bool,
    on_done: impl FnOnce(Option<bool>) + Send + 'static,
) {
    submit_mta(move || {
        let applied = set_night_light_enabled(enable);
        if applied.is_none() {
            std::thread::spawn(|| {
                let _ = shell_win32::open_settings_uri("ms-settings:nightlight");
            });
        }
        let reconciled = read_night_light_enabled();
        on_done(reconciled);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_win11_off_blob() -> Vec<u8> {
        // Standard Windows 11 CloudStore Night Light OFF blob (`len = 31`, byte 18 = `0x13`).
        vec![
            0x43, 0x42, 0x01, 0x00, 0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06, 0x10, 0x20, 0x30, 0x40,
            0x50, 0x00, 0x2A, 0x2B, 0x13, 0x10, 0x43, 0x42, 0x01, 0x00, 0xD0, 0x0A, 0x02, 0xC6,
            0x14, 0x00, 0x00,
        ]
    }

    #[test]
    fn night_light_cloudstore_blob_round_trip_off_to_on_to_off_and_rejects_malformed() {
        let off = sample_win11_off_blob();
        assert_eq!(parse_night_light_enabled(&off), Some(false));

        // 1. Off -> On
        let on = patch_night_light_blob(&off, true).expect("Off -> On patch must succeed");
        assert_eq!(parse_night_light_enabled(&on), Some(true));
        assert_eq!(on.len(), off.len() + 2);
        assert_eq!(on[18], 0x15);
        assert_eq!(&on[23..25], &[0x10, 0x00]);
        assert_eq!(on[10], 0x11, "first non-0xFF version byte [10] must increment");
        assert_eq!(&on[25..], &off[23..], "tail bytes after offset 23 must stay intact");

        // Idempotent no-op returns None
        assert!(patch_night_light_blob(&on, true).is_none());

        // 2. On -> Off round-trip
        let back_off = patch_night_light_blob(&on, false).expect("On -> Off patch must succeed");
        assert_eq!(parse_night_light_enabled(&back_off), Some(false));
        assert_eq!(back_off.len(), off.len());
        assert_eq!(back_off[18], 0x13);
        assert_eq!(back_off[10], 0x12, "version counter must increment again");
        assert_eq!(
            &back_off[11..],
            &off[11..],
            "all payload bytes except version counter must match original OFF blob"
        );

        // 3. Version counter skips 0xFF bytes in `[10..15]`
        let mut ff_blob = sample_win11_off_blob();
        ff_blob[10] = 0xFF;
        ff_blob[11] = 0xFF;
        ff_blob[12] = 0x05;
        let ff_on = patch_night_light_blob(&ff_blob, true).expect("0xFF carry skip");
        assert_eq!(ff_on[10], 0xFF);
        assert_eq!(ff_on[11], 0xFF);
        assert_eq!(ff_on[12], 0x06);

        // 4. Malformed / truncated / future unrecognized layouts MUST safely return None!
        assert_eq!(parse_night_light_enabled(&[]), None);
        assert_eq!(parse_night_light_enabled(&[0u8; 10]), None);
        assert_eq!(patch_night_light_blob(&[0u8; 31], true), None);

        let mut bad_state = sample_win11_off_blob();
        bad_state[18] = 0x99;
        assert_eq!(parse_night_light_enabled(&bad_state), None);
        assert_eq!(patch_night_light_blob(&bad_state, true), None);

        // Enabled state byte `0x15` without `[0x10, 0x00]` marker at 23..25 must also be rejected!
        let mut bad_on_marker = sample_win11_off_blob();
        bad_on_marker[18] = 0x15;
        bad_on_marker[23] = 0xAA;
        assert_eq!(parse_night_light_enabled(&bad_on_marker), None);
        assert_eq!(patch_night_light_blob(&bad_on_marker, false), None);

        // Live read on host OS must never panic.
        let _ = read_night_light_enabled();
    }
}

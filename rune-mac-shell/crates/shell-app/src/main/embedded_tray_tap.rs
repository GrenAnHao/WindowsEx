//! Compile-time embedded `tray_tap.dll` payload and registration helper.

#[cfg(windows)]
pub(crate) const EMBEDDED_TRAY_TAP_DLL: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/tray_tap.dll"));

#[cfg(not(windows))]
pub(crate) const EMBEDDED_TRAY_TAP_DLL: &[u8] = &[];

/// Registers the compile-time embedded `tray_tap.dll` with `shell-win32` so live sessions
/// automatically fall back to `%LOCALAPPDATA%\rune-mac-shell\bin\` when no sibling DLL exists.
pub(crate) fn register_embedded_tray_tap_dll() {
    shell_win32::register_embedded_tray_tap_dll(EMBEDDED_TRAY_TAP_DLL);
}

#[cfg(all(test, windows))]
mod tests {
    use super::EMBEDDED_TRAY_TAP_DLL;

    #[test]
    fn embedded_tray_tap_dll_is_valid_pe_with_hook_export() {
        let bytes = EMBEDDED_TRAY_TAP_DLL;
        assert!(
            bytes.len() >= 4096,
            "embedded tray_tap.dll unexpectedly small: {} bytes",
            bytes.len()
        );
        assert_eq!(&bytes[0..2], b"MZ");
        let pe_off = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
        assert!(
            pe_off + 4 <= bytes.len(),
            "invalid PE e_lfanew offset {pe_off}"
        );
        assert_eq!(&bytes[pe_off..pe_off + 4], b"PE\0\0");
        let sym = b"tray_tap_getmsg_proc";
        assert!(
            bytes.windows(sym.len()).any(|w| w == sym),
            "embedded tray_tap.dll missing tray_tap_getmsg_proc export symbol"
        );
    }
}

use super::*;

pub(crate) fn make_entry(
    id: &str,
    hwnd: isize,
    uid: u32,
    exe_name: &str,
    guid: Option<&str>,
    is_promoted: bool,
) -> TrayIconEntry {
    TrayIconEntry {
        id: id.to_string(),
        hwnd,
        uid,
        callback_message: 0x0401,
        version: NOTIFYICON_VERSION_4,
        exe_name: exe_name.to_string(),
        tooltip: id.to_string(),
        icon: None,
        guid: guid.map(str::to_string),
        is_visible: true,
        is_promoted,
        ..Default::default()
    }
}

pub(crate) fn dummy_icon() -> IconRgba {
    IconRgba {
        width: 2,
        height: 2,
        pixels: vec![255u8; 16],
    }
}

pub(crate) fn solid_rgba_icon(r: u8, g: u8, b: u8, a: u8) -> IconRgba {
    let mut pixels = Vec::with_capacity(4 * 4 * 4);
    for _ in 0..16 {
        pixels.extend_from_slice(&[r, g, b, a]);
    }
    IconRgba {
        width: 4,
        height: 4,
        pixels,
    }
}

pub(crate) fn make_slot_sample(
    owner_hwnd: isize,
    uid: u32,
    raw_hicon: isize,
    i_bitmap: i32,
    dw_state: u32,
    tooltip: &str,
    exe_path: &str,
) -> RawToolbarSlotSample {
    RawToolbarSlotSample {
        container: TrayToolbarContainer::SysPagerPromoted,
        owner_hwnd,
        uid,
        callback_message: 0x0401,
        version: NOTIFYICON_VERSION_4,
        raw_hicon,
        i_bitmap,
        fs_state: 0x04,
        dw_state,
        tooltip: tooltip.to_string(),
        exe_path: exe_path.to_string(),
        guid: None,
        hwnd_valid: true,
        source_toolbar_hwnd: 0,
        toolbar_command_id: 0,
        is_promoted: true,
    }
}

use super::*;

fn write_u32(buf: &mut [u8], offset: usize, value: u32) {
    buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_utf16(buf: &mut [u8], offset: usize, max_bytes: usize, text: &str) {
    let end = offset + max_bytes;
    buf[offset..end].fill(0);
    let mut cur = offset;
    for unit in text.encode_utf16() {
        if cur + 2 > end - 2 {
            break;
        }
        buf[cur..cur + 2].copy_from_slice(&unit.to_le_bytes());
        cur += 2;
    }
}

#[test]
fn shared_memory_structs_match_byte_exact_layout_and_names() {
    assert_eq!(std::mem::size_of::<TrayTapActive>(), 32);
    assert_eq!(std::mem::size_of::<TrayTapSharedConfig>(), 536);

    let active = TrayTapActive::new(12345, 0x0000_0000_0012_0340, 7);
    assert!(active.is_valid());
    assert_eq!(active.magic, 0x4150_5452);

    let pipe = tray_tap_pipe_name(12345);
    let stop = tray_tap_stop_event_name(12345);
    assert_eq!(pipe, r"\\.\pipe\rune-mac-shell-tray-tap-12345");
    assert_eq!(stop, r"Local\RuneMacShellTrayTapStop_12345");
    assert_eq!(
        tray_tap_config_shm_name(12345),
        r"Local\RuneMacShellTrayTapCfg_12345"
    );

    let cfg = TrayTapSharedConfig::new(12345, 0x0012_0340, &pipe, &stop).unwrap();
    assert!(cfg.is_valid());
    assert_eq!(cfg.magic, 0x4350_5452);
    assert_eq!(cfg.pipe_name_string(), pipe);
    assert_eq!(cfg.stop_event_name_string(), stop);
}

#[test]
fn parse_win11_26200_shelltraydata_full_fixture_with_sign_extended_handles_guid_and_balloon() {
    let mut raw = vec![0u8; 964];
    write_u32(&mut raw, 0, TRAY_TAP_SHELL_MAGIC);
    write_u32(&mut raw, 4, TAP_NIM_MODIFY);
    write_u32(&mut raw, 8, 960);
    // High-bit-set 4-byte handle -> must sign-extend on x64 (`0xFFFF_FFFF_8001_2340`).
    write_u32(&mut raw, 12, 0x8001_2340);
    write_u32(&mut raw, 16, 42);
    let flags = TAP_NIF_MESSAGE
        | TAP_NIF_ICON
        | TAP_NIF_TIP
        | TAP_NIF_STATE
        | TAP_NIF_INFO
        | TAP_NIF_GUID;
    write_u32(&mut raw, 20, flags);
    write_u32(&mut raw, 24, 0x0401);
    write_u32(&mut raw, 28, 0x9ABC_0010);
    write_utf16(&mut raw, 32, 256, "微信 - 有新消息");
    write_u32(&mut raw, 288, TAP_NIS_HIDDEN);
    write_u32(&mut raw, 292, TAP_NIS_HIDDEN | TAP_NIS_SHAREDICON);
    write_utf16(&mut raw, 296, 512, "收到一条来自张三的消息");
    write_u32(&mut raw, 808, 4);
    write_utf16(&mut raw, 812, 128, "微信通知");
    write_u32(&mut raw, 940, 0x0000_0001); // NIIF_INFO
    let guid = [
        0x78, 0x56, 0x34, 0x12, 0x34, 0x12, 0x78, 0x56, 0x9A, 0xBC, 0xDE, 0xF0, 0x11, 0x22,
        0x33, 0x44,
    ];
    raw[944..960].copy_from_slice(&guid);
    write_u32(&mut raw, 960, 0xF000_1234);

    let parsed = parse_raw_shell_tray_data(&raw).expect("valid Win11 26200 SHELLTRAYDATA");
    assert_eq!(parsed.dw_message, TAP_NIM_MODIFY);
    assert_eq!(parsed.cb_size, 960);
    assert_eq!(parsed.owner_hwnd, 0x8001_2340u32 as i32 as isize);
    assert!(parsed.owner_hwnd < 0, "4-byte handle must be sign-extended");
    assert_eq!(parsed.uid, 42);
    assert_eq!(parsed.u_flags, flags);
    assert_eq!(parsed.u_callback_message, 0x0401);
    assert_eq!(parsed.hicon, 0x9ABC_0010u32 as i32 as isize);
    assert_eq!(parsed.tip, "微信 - 有新消息");
    assert_eq!(parsed.dw_state, TAP_NIS_HIDDEN);
    assert_eq!(parsed.dw_state_mask, TAP_NIS_HIDDEN | TAP_NIS_SHAREDICON);
    assert_eq!(parsed.info, "收到一条来自张三的消息");
    assert_eq!(parsed.u_timeout_or_version, 4);
    assert_eq!(parsed.info_title, "微信通知");
    assert_eq!(parsed.dw_info_flags, 0x0000_0001);
    assert_eq!(parsed.guid_bytes, Some(guid));
    assert_eq!(
        parsed.balloon_hicon,
        Some(0xF000_1234u32 as i32 as isize)
    );

    let win_guid = guid_from_windows_bytes(&guid);
    assert_eq!(win_guid.data1, 0x1234_5678);
    assert_eq!(win_guid.data2, 0x1234);
    assert_eq!(win_guid.data3, 0x5678);
    assert_eq!(win_guid.data4, [0x9A, 0xBC, 0xDE, 0xF0, 0x11, 0x22, 0x33, 0x44]);
}

#[test]
fn parse_shelltraydata_rejects_bad_magic_and_short_buffers_and_zero_guid() {
    // Short buffer (< 40 bytes)
    assert!(parse_raw_shell_tray_data(&[0u8; 39]).is_none());

    // Wrong magic
    let mut bad = vec![0u8; 960];
    write_u32(&mut bad, 0, 0xDEAD_BEEF);
    assert!(parse_raw_shell_tray_data(&bad).is_none());

    // Minimal 40-byte NIM_DELETE packet
    let mut min_pkt = vec![0u8; 40];
    write_u32(&mut min_pkt, 0, TRAY_TAP_SHELL_MAGIC);
    write_u32(&mut min_pkt, 4, TAP_NIM_DELETE);
    write_u32(&mut min_pkt, 8, 956);
    write_u32(&mut min_pkt, 12, 0x0004_0506);
    write_u32(&mut min_pkt, 16, 7);
    let parsed_min = parse_raw_shell_tray_data(&min_pkt).expect("minimal 40B packet valid");
    assert_eq!(parsed_min.dw_message, TAP_NIM_DELETE);
    assert_eq!(parsed_min.owner_hwnd, 0x0004_0506);
    assert_eq!(parsed_min.uid, 7);
    assert!(parsed_min.tip.is_empty());
    assert!(parsed_min.guid_bytes.is_none());
    assert!(parsed_min.balloon_hicon.is_none());

    // NIF_GUID set with all-zero GUID bytes -> treated as None
    let mut zero_guid = vec![0u8; 960];
    write_u32(&mut zero_guid, 0, TRAY_TAP_SHELL_MAGIC);
    write_u32(&mut zero_guid, 4, TAP_NIM_ADD);
    write_u32(&mut zero_guid, 20, TAP_NIF_GUID | TAP_NIF_INFO);
    // Empty szInfo with NIF_INFO -> represents balloon withdrawal
    let parsed_zero = parse_raw_shell_tray_data(&zero_guid).expect("valid packet");
    assert!(parsed_zero.guid_bytes.is_none());
    assert_eq!(parsed_zero.info, "");
    assert_eq!(parsed_zero.info_title, "");
}

#[test]
fn ipc_roundtrip_hello_notify_icon_and_detached() {
    // 1. Hello
    let hello = TapFrame::Hello(TapHello {
        explorer_pid: 4321,
        tray_tid: 8765,
        tray_hwnd: 0x0001_00A0,
        dll_abi_flags: TAP_ABI_FLAG_DUAL_BG_RGBA | TAP_ABI_FLAG_WATCHDOG,
    });
    let wire = encode_tap_frame(1, &hello).unwrap();
    assert_eq!(&wire[0..4], b"RTAP");
    assert_eq!(wire.len(), TAP_FRAME_HEADER_LEN + TAP_HELLO_PAYLOAD_LEN);
    let (hdr, decoded) = decode_tap_frame(&wire).unwrap();
    assert_eq!(hdr.seq, 1);
    assert_eq!(hdr.version, 1);
    assert_eq!(decoded, hello);

    // 2. NotifyIcon with icon RGBA + GUID + balloon
    let pixels = vec![0x11, 0x22, 0x33, 0xFF, 0x44, 0x55, 0x66, 0x80, 0, 0, 0, 0, 255, 255, 255, 255];
    let notify = TapFrame::NotifyIcon(TapNotifyIcon {
        dw_message: TAP_NIM_MODIFY,
        uid: 100,
        owner_hwnd: -0x7FFF_DC00,
        u_flags: TAP_NIF_MESSAGE | TAP_NIF_ICON | TAP_NIF_TIP | TAP_NIF_INFO | TAP_NIF_GUID,
        u_callback_message: 0x0401,
        dw_state: 0,
        dw_state_mask: TAP_NIS_HIDDEN,
        u_timeout_or_version: 4,
        dw_info_flags: 1,
        guid_bytes: Some([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]),
        tip: "Clash Verge".into(),
        info: "代理已开启".into(),
        info_title: "Clash".into(),
        icon_rgba: Some(TapIconRgba {
            width: 2,
            height: 2,
            pixels,
        }),
    });
    let wire2 = encode_tap_frame(2, &notify).unwrap();
    let (hdr2, decoded2) = decode_tap_frame(&wire2).unwrap();
    assert_eq!(hdr2.seq, 2);
    assert_eq!(decoded2, notify);

    // 3. Detached
    let detached = TapFrame::Detached(TapDetachReason::TrayWindowDestroyed);
    let wire3 = encode_tap_frame(3, &detached).unwrap();
    assert_eq!(wire3.len(), TAP_FRAME_HEADER_LEN + TAP_DETACHED_PAYLOAD_LEN);
    let (hdr3, decoded3) = decode_tap_frame(&wire3).unwrap();
    assert_eq!(hdr3.seq, 3);
    assert_eq!(decoded3, detached);
}

#[test]
fn ipc_decoder_rejects_malformed_oversized_and_trailing_frames() {
    // Bad magic
    let mut wire = encode_tap_frame(1, &TapFrame::Detached(TapDetachReason::HostStopEvent)).unwrap();
    wire[0] = b'X';
    assert!(matches!(decode_tap_frame(&wire), Err(TapCodecError::BadMagic(_))));

    // Bad version
    let mut wire = encode_tap_frame(1, &TapFrame::Detached(TapDetachReason::HostStopEvent)).unwrap();
    wire[4..6].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(decode_tap_frame(&wire), Err(TapCodecError::UnsupportedVersion(2)));

    // Payload len > MAX_IPC_PAYLOAD_LEN
    let mut hdr = [0u8; TAP_FRAME_HEADER_LEN];
    hdr[0..4].copy_from_slice(&TRAY_TAP_IPC_MAGIC.to_le_bytes());
    hdr[4..6].copy_from_slice(&1u16.to_le_bytes());
    hdr[6..8].copy_from_slice(&2u16.to_le_bytes());
    hdr[8..12].copy_from_slice(&(MAX_IPC_PAYLOAD_LEN + 1).to_le_bytes());
    assert_eq!(
        decode_tap_frame_header(&hdr),
        Err(TapCodecError::PayloadTooLarge(MAX_IPC_PAYLOAD_LEN + 1))
    );

    // Trailing garbage byte inside NotifyIcon payload
    let notify = TapFrame::NotifyIcon(TapNotifyIcon {
        dw_message: TAP_NIM_ADD,
        uid: 1,
        owner_hwnd: 0x1000,
        u_flags: TAP_NIF_TIP,
        u_callback_message: 0,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid_bytes: None,
        tip: "ok".into(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: None,
    });
    let mut wire_extra = encode_tap_frame(9, &notify).unwrap();
    wire_extra.push(0xAA);
    let new_len = (wire_extra.len() - TAP_FRAME_HEADER_LEN) as u32;
    wire_extra[8..12].copy_from_slice(&new_len.to_le_bytes());
    assert_eq!(decode_tap_frame(&wire_extra), Err(TapCodecError::TrailingBytes(1)));

    // Non-zero reserved bytes in NotifyIcon
    let mut wire_res = encode_tap_frame(10, &notify).unwrap();
    wire_res[TAP_FRAME_HEADER_LEN + 42..TAP_FRAME_HEADER_LEN + 44]
        .copy_from_slice(&1u16.to_le_bytes());
    assert_eq!(decode_tap_frame(&wire_res), Err(TapCodecError::NonZeroReserved(1)));

    // Mismatched RGBA length
    let mut wire_rgba = encode_tap_frame(11, &notify).unwrap();
    wire_rgba[TAP_FRAME_HEADER_LEN + 41] = 1; // has_icon_rgba = 1
    wire_rgba[TAP_FRAME_HEADER_LEN + 60..TAP_FRAME_HEADER_LEN + 62]
        .copy_from_slice(&16u16.to_le_bytes());
    wire_rgba[TAP_FRAME_HEADER_LEN + 62..TAP_FRAME_HEADER_LEN + 64]
        .copy_from_slice(&16u16.to_le_bytes());
    assert_eq!(
        decode_tap_frame(&wire_rgba),
        Err(TapCodecError::InvalidRgbaLength {
            expected: 16 * 16 * 4,
            actual: 0,
        })
    );
}

#[test]
fn rtpr_rect_table_structs_match_byte_exact_layout_and_name() {
    assert_eq!(std::mem::size_of::<TrayTapRectEntry>(), 48);
    assert_eq!(std::mem::size_of::<TrayTapRectTable>(), 1552);
    assert_eq!(TRAY_TAP_MAX_RECTS, 32);
    assert_eq!(TRAY_TAP_RECTS_MAGIC, u32::from_le_bytes(*b"RTPR"));
    assert_eq!(TAP_ABI_FLAG_RECT_ANSWER, 0x4);
    assert_eq!(
        std::mem::offset_of!(TrayTapRectEntry, hwnd),
        0
    );
    assert_eq!(
        std::mem::offset_of!(TrayTapRectEntry, uid),
        8
    );
    assert_eq!(
        std::mem::offset_of!(TrayTapRectEntry, has_guid),
        12
    );
    assert_eq!(
        std::mem::offset_of!(TrayTapRectEntry, guid),
        16
    );
    assert_eq!(
        std::mem::offset_of!(TrayTapRectEntry, left),
        32
    );
    assert_eq!(
        std::mem::offset_of!(TrayTapRectTable, entries),
        16
    );
    assert_eq!(
        tray_tap_rects_shm_name(12345),
        r"Local\RuneMacShellTrayTapRects_12345"
    );
}

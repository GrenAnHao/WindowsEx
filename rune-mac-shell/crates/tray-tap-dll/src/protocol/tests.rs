use super::*;

fn write_utf16_le(buf: &mut [u8], off: usize, max_units: usize, text: &str) {
    for (i, u) in text
        .encode_utf16()
        .take(max_units.saturating_sub(1))
        .enumerate()
    {
        let p = off + i * 2;
        buf[p..p + 2].copy_from_slice(&u.to_le_bytes());
    }
}

#[test]
fn shared_memory_structs_match_design_sizes_and_offsets() {
    assert_eq!(std::mem::size_of::<TrayTapActive>(), 32);
    assert_eq!(std::mem::size_of::<TrayTapSharedConfig>(), 536);

    let active = TrayTapActive {
        magic: ACTIVE_MAGIC,
        version: SHM_VERSION,
        host_pid: 12345,
        reserved: 0,
        target_hwnd: 0x0000_0000_0012_0340,
        seq: 7,
    };
    let bytes = active.to_bytes();
    assert_eq!(&bytes[0..4], b"RTPA");
    assert_eq!(TrayTapActive::from_bytes(&bytes), Some(active));

    // Build 536-byte config manually at exact offsets (+0, +4, +8, +12, +16, +24, +280).
    let mut cfg_bytes = vec![0u8; 536];
    cfg_bytes[0..4].copy_from_slice(b"RTPC");
    cfg_bytes[4..8].copy_from_slice(&1u32.to_le_bytes());
    cfg_bytes[8..12].copy_from_slice(&12345u32.to_le_bytes());
    cfg_bytes[16..24].copy_from_slice(&0x0012_0340u64.to_le_bytes());
    write_utf16_le(
        &mut cfg_bytes,
        24,
        128,
        r"\\.\pipe\rune-mac-shell-tray-tap-12345",
    );
    write_utf16_le(
        &mut cfg_bytes,
        280,
        128,
        r"Local\RuneMacShellTrayTapStop_12345",
    );

    let parsed = TrayTapSharedConfig::from_bytes(&cfg_bytes).expect("valid shared config");
    assert_eq!(parsed.host_pid, 12345);
    assert_eq!(parsed.target_hwnd, 0x0012_0340);
    let pipe = String::from_utf16_lossy(
        parsed.pipe_name_wide_nul().strip_suffix(&[0]).unwrap(),
    );
    let stop = String::from_utf16_lossy(
        parsed.stop_event_name_wide_nul().strip_suffix(&[0]).unwrap(),
    );
    assert_eq!(pipe, r"\\.\pipe\rune-mac-shell-tray-tap-12345");
    assert_eq!(stop, r"Local\RuneMacShellTrayTapStop_12345");
}

#[test]
fn parse_win11_26200_shell_tray_data_full_sample_with_sign_extension() {
    let mut buf = vec![0u8; 964];
    buf[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
    buf[4..8].copy_from_slice(&NIM_MODIFY.to_le_bytes());
    buf[8..12].copy_from_slice(&960u32.to_le_bytes());
    // High-bit-set 32-bit HWND and HICON to verify sign extension!
    buf[12..16].copy_from_slice(&0x8001_0002u32.to_le_bytes());
    buf[16..20].copy_from_slice(&42u32.to_le_bytes());
    let flags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_STATE | NIF_INFO | NIF_GUID;
    buf[20..24].copy_from_slice(&flags.to_le_bytes());
    buf[24..28].copy_from_slice(&0x8123u32.to_le_bytes());
    buf[28..32].copy_from_slice(&0x8765_4321u32.to_le_bytes());
    write_utf16_le(&mut buf, 32, 128, "微信 72°C");
    buf[288..292].copy_from_slice(&NIS_HIDDEN.to_le_bytes());
    buf[292..296].copy_from_slice(&(NIS_HIDDEN | NIS_SHAREDICON).to_le_bytes());
    write_utf16_le(&mut buf, 296, 256, "收到一条新消息");
    buf[808..812].copy_from_slice(&4u32.to_le_bytes());
    write_utf16_le(&mut buf, 812, 64, "系统通知");
    buf[940..944].copy_from_slice(&0x0000_0004u32.to_le_bytes());
    let guid = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    buf[944..960].copy_from_slice(&guid);
    buf[960..964].copy_from_slice(&0x9000_0010u32.to_le_bytes());

    let parsed = parse_shell_tray_data(&buf).expect("parse Win11 26200 sample");
    assert_eq!(parsed.dw_message, NIM_MODIFY);
    assert_eq!(parsed.cb_size, 960);
    assert_eq!(parsed.owner_hwnd, 0x8001_0002u32 as i32 as i64);
    assert!(parsed.owner_hwnd < 0, "4-byte handle must be sign-extended");
    assert_eq!(parsed.uid, 42);
    assert_eq!(parsed.u_flags, flags);
    assert_eq!(parsed.u_callback_message, 0x8123);
    assert_eq!(parsed.raw_hicon, 0x8765_4321u32 as i32 as i64);
    assert!(parsed.raw_hicon < 0, "4-byte hIcon must be sign-extended");
    assert_eq!(parsed.tip, "微信 72°C");
    assert_eq!(parsed.dw_state, NIS_HIDDEN);
    assert_eq!(parsed.dw_state_mask, NIS_HIDDEN | NIS_SHAREDICON);
    assert_eq!(parsed.info, "收到一条新消息");
    assert_eq!(parsed.u_timeout_or_version, 4);
    assert_eq!(parsed.info_title, "系统通知");
    assert_eq!(parsed.dw_info_flags, 4);
    assert_eq!(parsed.guid, Some(guid));
    assert_eq!(parsed.raw_balloon_icon, 0x9000_0010u32 as i32 as i64);
}

#[test]
fn parse_shell_tray_data_rejects_short_or_bad_magic_and_zero_guid() {
    assert!(parse_shell_tray_data(&[0u8; 39]).is_none());

    let mut bad_magic = vec![0u8; 960];
    bad_magic[0..4].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
    assert!(parse_shell_tray_data(&bad_magic).is_none());

    // Minimal 40-byte NIM_DELETE must parse cleanly without OOB reads.
    let mut min_del = vec![0u8; 40];
    min_del[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
    min_del[4..8].copy_from_slice(&NIM_DELETE.to_le_bytes());
    min_del[12..16].copy_from_slice(&0x0010_0020u32.to_le_bytes());
    min_del[16..20].copy_from_slice(&7u32.to_le_bytes());
    let del = parse_shell_tray_data(&min_del).expect("minimal 40B delete");
    assert_eq!(del.dw_message, NIM_DELETE);
    assert_eq!(del.owner_hwnd, 0x0010_0020);
    assert_eq!(del.uid, 7);
    assert_eq!(del.guid, None);

    // NIF_GUID set with all-zero GUID bytes yields None.
    let mut zero_guid = vec![0u8; 960];
    zero_guid[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
    zero_guid[20..24].copy_from_slice(&NIF_GUID.to_le_bytes());
    let parsed = parse_shell_tray_data(&zero_guid).expect("zero guid");
    assert_eq!(parsed.guid, None);
}

#[test]
fn ipc_frame_roundtrip_hello_notify_icon_and_detached() {
    let hello = TapFrame::Hello(TapHello {
        explorer_pid: 4321,
        tray_tid: 8765,
        tray_hwnd: 0x0000_0000_000A_0010,
        dll_abi_flags: ABI_FLAG_DUAL_BG_RGBA | ABI_FLAG_WATCHDOG_ACTIVE,
    });
    let raw_hello = encode_frame(1, &hello).expect("encode hello");
    assert_eq!(&raw_hello[0..4], b"RTAP");
    assert_eq!(raw_hello.len(), IPC_HEADER_LEN + HELLO_PAYLOAD_LEN);
    let (hdr, dec_hello) = decode_frame(&raw_hello).expect("decode hello");
    assert_eq!(hdr.seq, 1);
    assert_eq!(hdr.kind, FRAME_KIND_HELLO);
    assert_eq!(dec_hello, hello);

    let rgba = vec![10, 20, 30, 255, 40, 50, 60, 128, 0, 0, 0, 0, 255, 255, 255, 255];
    let notify = TapFrame::NotifyIcon(TapNotifyIcon {
        dw_message: NIM_ADD,
        uid: 9,
        owner_hwnd: -0x7FFF_0000,
        u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_GUID | NIF_INFO,
        u_callback_message: 0x8001,
        dw_state: 0,
        dw_state_mask: NIS_HIDDEN,
        u_timeout_or_version: 4,
        dw_info_flags: 1,
        guid: Some([0xAB; 16]),
        icon_width: 2,
        icon_height: 2,
        tip: "Clash Verge".into(),
        info: "Connected".into(),
        info_title: "Proxy".into(),
        icon_rgba: Some(rgba),
    });
    let raw_notify = encode_frame(2, &notify).expect("encode notify");
    let (hdr2, dec_notify) = decode_frame(&raw_notify).expect("decode notify");
    assert_eq!(hdr2.seq, 2);
    assert_eq!(hdr2.kind, FRAME_KIND_NOTIFY_ICON);
    assert_eq!(dec_notify, notify);

    let detached = TapFrame::Detached(DetachReason::HostProcessExited);
    let raw_det = encode_frame(3, &detached).expect("encode detached");
    assert_eq!(raw_det.len(), IPC_HEADER_LEN + DETACHED_PAYLOAD_LEN);
    let (hdr3, dec_det) = decode_frame(&raw_det).expect("decode detached");
    assert_eq!(hdr3.seq, 3);
    assert_eq!(hdr3.kind, FRAME_KIND_DETACHED);
    assert_eq!(dec_det, detached);
}

#[test]
fn ipc_decoder_rejects_corrupt_and_oversized_frames() {
    let mut hello = encode_frame(
        1,
        &TapFrame::Hello(TapHello {
            explorer_pid: 1,
            tray_tid: 2,
            tray_hwnd: 3,
            dll_abi_flags: 3,
        }),
    )
    .unwrap();

    // Trailing garbage rejected.
    let mut with_extra = hello.clone();
    with_extra.push(0xFF);
    assert_eq!(
        decode_frame(&with_extra),
        Err(ProtocolError::PayloadLengthMismatch)
    );

    // Bad magic rejected.
    let mut bad_magic = hello.clone();
    bad_magic[0] = b'X';
    assert_eq!(decode_frame(&bad_magic), Err(ProtocolError::InvalidMagic));

    // Oversized payload_len (> 256 KiB) rejected in header check.
    hello[8..12].copy_from_slice(&(MAX_IPC_PAYLOAD_LEN + 1).to_le_bytes());
    assert_eq!(decode_header(&hello), Err(ProtocolError::PayloadTooLarge));

    // Invalid icon RGBA length rejected on encode.
    let bad_icon = TapFrame::NotifyIcon(TapNotifyIcon {
        dw_message: NIM_ADD,
        uid: 1,
        owner_hwnd: 1,
        u_flags: NIF_ICON,
        u_callback_message: 0,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid: None,
        icon_width: 4,
        icon_height: 4,
        tip: String::new(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: Some(vec![0u8; 12]),
    });
    assert_eq!(
        encode_frame(1, &bad_icon),
        Err(ProtocolError::InvalidIconDimensions)
    );

    // NIM_SETVERSION with uFlags == 0 must still parse uTimeoutOrVersion at +808.
    let mut set_ver = vec![0u8; 960];
    set_ver[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
    set_ver[4..8].copy_from_slice(&NIM_SETVERSION.to_le_bytes());
    set_ver[12..16].copy_from_slice(&0x0040_0050u32.to_le_bytes());
    set_ver[16..20].copy_from_slice(&3u32.to_le_bytes());
    set_ver[20..24].copy_from_slice(&0u32.to_le_bytes()); // uFlags == 0
    set_ver[808..812].copy_from_slice(&4u32.to_le_bytes());
    let parsed_ver = parse_shell_tray_data(&set_ver).expect("NIM_SETVERSION");
    assert_eq!(parsed_ver.dw_message, NIM_SETVERSION);
    assert_eq!(parsed_ver.u_flags, 0);
    assert_eq!(parsed_ver.u_timeout_or_version, 4);

    // NIF_INFO with empty szInfo parses as empty string (balloon withdrawal).
    let mut withdraw = vec![0u8; 960];
    withdraw[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
    withdraw[4..8].copy_from_slice(&NIM_MODIFY.to_le_bytes());
    withdraw[20..24].copy_from_slice(&NIF_INFO.to_le_bytes());
    let parsed_wd = parse_shell_tray_data(&withdraw).expect("NIF_INFO withdraw");
    assert_eq!(parsed_wd.u_flags, NIF_INFO);
    assert!(parsed_wd.info.is_empty());

    // Decoder rejects non-zero reserved, bad boolean flag, and invalid detach reason.
    let mut notify_wire = encode_frame(
        5,
        &TapFrame::NotifyIcon(TapNotifyIcon {
            dw_message: NIM_DELETE,
            uid: 1,
            owner_hwnd: 1,
            u_flags: 0,
            u_callback_message: 0,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid: None,
            icon_width: 0,
            icon_height: 0,
            tip: String::new(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: None,
        }),
    )
    .unwrap();
    notify_wire[IPC_HEADER_LEN + 42] = 1; // reserved != 0
    assert_eq!(
        decode_frame(&notify_wire),
        Err(ProtocolError::NonZeroReserved)
    );
    notify_wire[IPC_HEADER_LEN + 42] = 0;
    notify_wire[IPC_HEADER_LEN + 40] = 2; // has_guid > 1
    assert_eq!(
        decode_frame(&notify_wire),
        Err(ProtocolError::InvalidBooleanFlag)
    );

    let mut bad_det = encode_frame(6, &TapFrame::Detached(DetachReason::PipeError)).unwrap();
    bad_det[IPC_HEADER_LEN..IPC_HEADER_LEN + 4].copy_from_slice(&99u32.to_le_bytes());
    assert_eq!(
        decode_frame(&bad_det),
        Err(ProtocolError::InvalidDetachReason)
    );
}

#[test]
fn rtpr_rect_table_query_decode_lookup_and_lresult_packing() {
    use crate::rect_answer::{
        TrayTapRectEntry, TrayTapRectTable, decode_rect_table_from_bytes, find_tap_rect_entry,
        pack_get_rect_lresult, parse_notify_icon_rect_query,
    };

    assert_eq!(std::mem::size_of::<TrayTapRectEntry>(), 48);
    assert_eq!(std::mem::size_of::<TrayTapRectTable>(), 1552);
    assert_eq!(ABI_FLAG_RECT_ANSWER, 0x4);
    assert_eq!(
        format_rects_shm_name_wide_nul(12345),
        encode_wide_nul(r"Local\RuneMacShellTrayTapRects_12345")
    );

    let guid = [
        0xC6, 0x1A, 0xAD, 0x80, 0x0C, 0x36, 0x59, 0x4A, 0xA6, 0x44, 0xB1, 0x03, 0x71, 0xCB, 0x3C,
        0xF7,
    ];
    let mut raw = vec![0u8; TRAY_TAP_RECTS_SIZE];
    raw[0..4].copy_from_slice(b"RTPR");
    raw[4..8].copy_from_slice(&1u32.to_le_bytes());
    raw[8..12].copy_from_slice(&4u32.to_le_bytes()); // even seq
    raw[12..16].copy_from_slice(&2u32.to_le_bytes()); // 2 entries

    // Entry 0: GUID icon
    raw[16..24].copy_from_slice(&(0x000D_0C9Ei64).to_le_bytes());
    raw[24..28].copy_from_slice(&0u32.to_le_bytes());
    raw[28..32].copy_from_slice(&1u32.to_le_bytes());
    raw[32..48].copy_from_slice(&guid);
    raw[48..52].copy_from_slice(&(-120i32).to_le_bytes());
    raw[52..56].copy_from_slice(&1080i32.to_le_bytes());
    raw[56..60].copy_from_slice(&(-96i32).to_le_bytes());
    raw[60..64].copy_from_slice(&1104i32.to_le_bytes());

    // Entry 1: legacy high-bit-set HWND + uid=7
    let base1 = 16 + 48;
    raw[base1..base1 + 8].copy_from_slice(&(0x8001_2340u32 as i32 as i64).to_le_bytes());
    raw[base1 + 8..base1 + 12].copy_from_slice(&7u32.to_le_bytes());
    raw[base1 + 32..base1 + 36].copy_from_slice(&1800i32.to_le_bytes());
    raw[base1 + 36..base1 + 40].copy_from_slice(&0i32.to_le_bytes());
    raw[base1 + 40..base1 + 44].copy_from_slice(&1824i32.to_le_bytes());
    raw[base1 + 44..base1 + 48].copy_from_slice(&28i32.to_le_bytes());

    let table = decode_rect_table_from_bytes(&raw).expect("even seqlock RTPR table decodes");
    assert_eq!(table.count, 2);

    // Odd seqlock must be rejected cleanly.
    raw[8..12].copy_from_slice(&5u32.to_le_bytes());
    assert!(decode_rect_table_from_bytes(&raw).is_none());

    // 40-byte x64 dwData==3 GUID query (msg=1 top/left, msg=2 h/w)
    let mut q40 = vec![0u8; 40];
    q40[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
    q40[4..8].copy_from_slice(&1u32.to_le_bytes());
    q40[8..12].copy_from_slice(&32u32.to_le_bytes());
    q40[24..40].copy_from_slice(&guid);
    let parsed_q40 = parse_notify_icon_rect_query(&q40).expect("40B dwData==3 query");
    let hit_guid = find_tap_rect_entry(&table, &parsed_q40).expect("GUID match");
    let pos_packed = pack_get_rect_lresult(1, &hit_guid).unwrap() as u32;
    assert_eq!((pos_packed & 0xFFFF) as i16 as i32, -120);
    assert_eq!(((pos_packed >> 16) & 0xFFFF) as i16 as i32, 1080);
    let size_packed = pack_get_rect_lresult(2, &hit_guid).unwrap() as u32;
    assert_eq!((size_packed & 0xFFFF) as i16 as i32, 24);
    assert_eq!(((size_packed >> 16) & 0xFFFF) as i16 as i32, 24);

    // 36-byte compact dwData==3 HWND-only fallback with high-bit-set HWND (sign-extend match)
    let mut q36 = vec![0u8; 36];
    q36[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
    q36[4..8].copy_from_slice(&2u32.to_le_bytes());
    q36[8..12].copy_from_slice(&28u32.to_le_bytes());
    q36[12..16].copy_from_slice(&0x8001_2340u32.to_le_bytes());
    let parsed_q36 = parse_notify_icon_rect_query(&q36).expect("36B dwData==3 query");
    let hit_hwnd = find_tap_rect_entry(&table, &parsed_q36).expect("HWND fallback match");
    assert_eq!(hit_hwnd.left, 1800);
    assert_eq!(pack_get_rect_lresult(3, &hit_hwnd), None);
}

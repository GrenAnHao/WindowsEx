#[test]
fn internal_get_window_text_reads_live_caption_without_sendmessage_hang() {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let titled = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("RuneNonBlockingCaptionTest"),
            WS_POPUP,
            -32000,
            -32000,
            16,
            16,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW titled dummy")
    };
    let empty = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            -32000,
            -32000,
            16,
            16,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW empty dummy")
    };

    assert_eq!(
        read_window_title_nonblocking(titled),
        "RuneNonBlockingCaptionTest"
    );
    assert!(has_window_title_nonblocking(titled));
    assert_eq!(read_window_title_nonblocking(empty), "");
    assert!(!has_window_title_nonblocking(empty));
    assert!(!is_manageable_foreground_window(titled.0 as isize));

    unsafe {
        let _ = DestroyWindow(titled);
        let _ = DestroyWindow(empty);
    }
}


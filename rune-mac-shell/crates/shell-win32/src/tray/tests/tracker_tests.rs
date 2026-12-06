use super::*;

#[test]
fn tray_tracker_starts_and_drops_cleanly() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        sanitize_tray_tooltip("\u{202a}火绒安全软件\r\n版本号：6.0\u{202c}"),
        "火绒安全软件 · 版本号：6.0"
    );
    let tracker = TrayTracker::start(|_items| {}).expect("TrayTracker should start");
    let snap = tracker.snapshot();
    for entry in &snap {
        assert!(entry.is_visible);
        assert!(!entry.tooltip.contains('\n') && !entry.tooltip.contains('\r'));
        if let Some(ref ic) = entry.icon {
            assert!(ic.width > 0 && ic.height > 0);
            assert_eq!(ic.pixels.len(), (ic.width * ic.height * 4) as usize);
        }
    }
    tracker.refresh_now();
    drop(tracker);
}

#[test]
fn tray_tracker_finite_timeout_loop_prunes_destroyed_window_without_registry_event() {
    use windows::Win32::UI::Shell::{
        NIF_GUID, NIF_MESSAGE, NIF_TIP, NOTIFYICONDATAW, Shell_NotifyIconW,
    };

    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let tracker = TrayTracker::start_with_proxy(|_| {}, true, true, false)
        .expect("TrayTracker should start");

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let owner_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("TrayCrashLivenessOwner"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW(TrayCrashLivenessOwner)")
    };
    let guid = GUID::from_u128(0x31415926_5358_4979_A323_846264338327);
    let guid_str = format_guid(&guid).expect("guid string");
    let mut tip = [0u16; 128];
    for (i, ch) in "CrashPruneProbe".encode_utf16().enumerate() {
        tip[i] = ch;
    }
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: owner_hwnd,
        uID: 77,
        uFlags: NIF_MESSAGE | NIF_TIP | NIF_GUID,
        uCallbackMessage: WM_USER + 0x77,
        szTip: tip,
        guidItem: guid,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }

    let mut appeared = false;
    for _ in 0..40 {
        if tracker
            .snapshot()
            .iter()
            .any(|e| e.guid.as_deref() == Some(guid_str.as_str()))
        {
            appeared = true;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(appeared, "NIM_ADD icon must appear in TrayTracker snapshot");

    // Destroy the owner window WITHOUT calling `Shell_NotifyIconW(NIM_DELETE)` (simulates
    // process crash / forced kill where `NotifyIconSettings` registry is untouched).
    unsafe {
        let _ = DestroyWindow(owner_hwnd);
    }

    let mut pruned = false;
    for _ in 0..60 {
        if !tracker
            .snapshot()
            .iter()
            .any(|e| e.guid.as_deref() == Some(guid_str.as_str()))
        {
            pruned = true;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        pruned,
        "destroyed tray owner window must be automatically pruned within 1.5s without NIM_DELETE or registry writes"
    );
    drop(tracker);
}

#[test]
fn tray_tracker_start_with_mode_is_non_blocking_and_never_hides_taskbar() {
    let _serial = LIVE_TRAY_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let start = Instant::now();
    let tracker = TrayTracker::start_with_mode(|_| {}, TrayProxyMode::OnDemand)
        .expect("TrayTracker::start_with_mode must start cleanly");
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(250),
        "TrayTracker::start_with_mode must return without blocking on COM/UIA/WIC scans (took {elapsed:?})"
    );
    assert!(
        !crate::explorer_guard::are_shell_taskbars_hidden(),
        "TrayTracker startup must never hide native taskbars before hide_taskbars_now()"
    );
    drop(tracker);
}

use super::*;

#[test]
fn cold_launch_hits_by_pid_and_promotes_when_not_foreground() {
    let mgr = LaunchTransactionManager::new();
    let t0 = Instant::now();
    let tx = mgr.begin_at(
        vec![r"C:\Apps\Code.exe".into()],
        HashSet::from([0x100]),
        0x050,
        DEFAULT_LAUNCH_TX_TTL,
        t0,
    );
    assert!(mgr.attach_pid_at(tx, 4242, t0 + Duration::from_millis(5)));

    // Existing window must never trigger promotion.
    assert_eq!(
        mgr.on_window_shown_at(
            0x100,
            4242,
            Some(r"C:\Apps\Code.exe"),
            None,
            0x050,
            t0 + Duration::from_millis(50),
        ),
        None
    );

    // Brand-new top-level window hits by PID and requests foreground promotion.
    let decision = mgr
        .on_window_shown_at(
            0x200,
            4242,
            Some(r"C:\Apps\Code.exe"),
            None,
            0x050,
            t0 + Duration::from_millis(180),
        )
        .expect("cold launch window should match");
    assert_eq!(decision.tx_id, tx);
    assert_eq!(decision.hwnd, 0x200);
    assert_eq!(decision.pid, Some(4242));
    assert!(decision.needs_foreground_promotion);
    assert!(!decision.is_splash_followup);

    // Repeated SHOW on the same HWND during SplashGrace is ignored.
    assert_eq!(
        mgr.on_window_shown_at(
            0x200,
            4242,
            Some(r"C:\Apps\Code.exe"),
            None,
            0x200,
            t0 + Duration::from_millis(250),
        ),
        None
    );
}

#[test]
fn single_instance_ipc_wake_hits_by_target_key_when_stub_pid_differs() {
    let mgr = LaunchTransactionManager::new();
    let t0 = Instant::now();
    let tx = mgr.begin_at(
        vec![r"C:\Program Files (x86)\Steam\steam.exe".into()],
        HashSet::new(),
        0x010,
        DEFAULT_LAUNCH_TX_TTL,
        t0,
    );
    // Transient ShellExecuteExW stub process PID=9001 forwards IPC to existing PID=3001.
    assert!(mgr.attach_pid_at(tx, 9001, t0 + Duration::from_millis(10)));

    let decision = mgr
        .on_window_shown_at(
            0x777,
            3001,
            Some(r"c:\program files (x86)\steam\steam.exe"),
            None,
            0x010,
            t0 + Duration::from_millis(220),
        )
        .expect("single-instance IPC wake should match via exe_key");
    assert_eq!(decision.tx_id, tx);
    assert_eq!(decision.hwnd, 0x777);
    assert_eq!(decision.pid, Some(3001));
    assert!(decision.needs_foreground_promotion);
}

#[test]
fn uwp_activation_hits_by_attached_pid_or_aumid_and_skips_redundant_promotion() {
    let mgr = LaunchTransactionManager::new();
    let t0 = Instant::now();
    let tx_pid = mgr.begin_at(
        vec!["Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into()],
        HashSet::new(),
        0x011,
        DEFAULT_LAUNCH_TX_TTL,
        t0,
    );
    assert!(mgr.attach_pid_at(tx_pid, 8888, t0 + Duration::from_millis(15)));

    // Direct PID match (already foreground -> needs_foreground_promotion == false).
    let d1 = mgr
        .on_window_shown_at(
            0x801,
            8888,
            Some(r"C:\Windows\System32\ApplicationFrameHost.exe"),
            None,
            0x801,
            t0 + Duration::from_millis(90),
        )
        .expect("UWP PID hit");
    assert_eq!(d1.tx_id, tx_pid);
    assert!(!d1.needs_foreground_promotion);

    // Second UWP launch where ApplicationFrameHost has a different PID -> hits via AUMID.
    let tx_aumid = mgr.begin_at(
        vec!["aumid:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()],
        HashSet::new(),
        0x011,
        DEFAULT_LAUNCH_TX_TTL,
        t0 + Duration::from_millis(100),
    );
    let d2 = mgr
        .on_window_shown_at(
            0x802,
            5555,
            Some(r"C:\Windows\System32\ApplicationFrameHost.exe"),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            0x011,
            t0 + Duration::from_millis(150),
        )
        .expect("UWP AUMID hit");
    assert_eq!(d2.tx_id, tx_aumid);
    assert!(d2.needs_foreground_promotion);
}

#[test]
fn user_foreground_switch_cancels_slow_launch_and_preserves_origin_return() {
    let mgr = LaunchTransactionManager::new();
    let t0 = Instant::now();
    let origin_fg = 0x111;
    let tx = mgr.begin_at(
        vec![r"C:\HeavyApp\heavy.exe".into()],
        HashSet::new(),
        origin_fg,
        DEFAULT_LAUNCH_TX_TTL,
        t0,
    );
    assert!(mgr.attach_pid_at(tx, 6000, t0 + Duration::from_millis(20)));

    // Closing Spotlight returns focus to `origin_fg` -> must NOT cancel the transaction!
    assert_eq!(
        mgr.on_user_foreground_change_at(origin_fg, 100, t0 + Duration::from_millis(40)),
        0
    );
    assert_eq!(mgr.active_count_at(t0 + Duration::from_millis(40)), 1);

    // User explicitly clicks Chrome (`0x222`, unrelated PID 200) -> cancels transaction!
    assert_eq!(
        mgr.on_user_foreground_change_at(0x222, 200, t0 + Duration::from_millis(500)),
        1
    );
    assert_eq!(mgr.active_count_at(t0 + Duration::from_millis(500)), 0);

    // HeavyApp finally appears 3 seconds later -> MUST NOT steal focus!
    assert_eq!(
        mgr.on_window_shown_at(
            0x900,
            6000,
            Some(r"C:\HeavyApp\heavy.exe"),
            None,
            0x222,
            t0 + Duration::from_secs(3),
        ),
        None
    );
}

#[test]
fn ttl_expiry_evicts_stale_transactions() {
    let mgr = LaunchTransactionManager::new();
    let t0 = Instant::now();
    let tx = mgr.begin_at(
        vec![r"C:\Slow\app.exe".into()],
        HashSet::new(),
        0x010,
        Duration::from_secs(4),
        t0,
    );
    assert!(mgr.attach_pid_at(tx, 7000, t0 + Duration::from_millis(10)));
    assert_eq!(mgr.active_count_at(t0 + Duration::from_secs(3)), 1);

    // At TTL boundary -> expired, no promotion.
    assert_eq!(
        mgr.on_window_shown_at(
            0xA01,
            7000,
            Some(r"C:\Slow\app.exe"),
            None,
            0x010,
            t0 + Duration::from_secs(4),
        ),
        None
    );
    assert_eq!(mgr.active_count_at(t0 + Duration::from_secs(4)), 0);
}

#[test]
fn splash_screen_to_main_window_receives_secondary_promotion_within_grace() {
    let mgr = LaunchTransactionManager::new();
    let t0 = Instant::now();
    let tx = mgr.begin_at(
        vec![r"C:\IDE\idea64.exe".into()],
        HashSet::new(),
        0x010,
        DEFAULT_LAUNCH_TX_TTL,
        t0,
    );
    assert!(mgr.attach_pid_at(tx, 9999, t0 + Duration::from_millis(10)));

    // 1. Splash screen appears at t+200ms -> enters 1.2s SplashGrace.
    let splash = mgr
        .on_window_shown_at(
            0xB01,
            9999,
            Some(r"C:\IDE\idea64.exe"),
            None,
            0x010,
            t0 + Duration::from_millis(200),
        )
        .expect("splash screen hit");
    assert!(!splash.is_splash_followup);
    assert!(splash.needs_foreground_promotion);
    assert_eq!(mgr.active_count_at(t0 + Duration::from_millis(200)), 1);

    // Foreground shifting to splash screen itself does NOT cancel the grace window.
    assert_eq!(
        mgr.on_user_foreground_change_at(0xB01, 9999, t0 + Duration::from_millis(250)),
        0
    );

    // 2. Real main window of same PID appears 700ms later (within 1.2s grace) -> secondary promotion & complete!
    let main_win = mgr
        .on_window_shown_at(
            0xB02,
            9999,
            Some(r"C:\IDE\idea64.exe"),
            None,
            0x010,
            t0 + Duration::from_millis(900),
        )
        .expect("main window splash follow-up hit");
    assert_eq!(main_win.tx_id, tx);
    assert_eq!(main_win.hwnd, 0xB02);
    assert!(main_win.is_splash_followup);
    assert!(main_win.needs_foreground_promotion);
    // Transaction is now completed and removed.
    assert_eq!(mgr.active_count_at(t0 + Duration::from_millis(900)), 0);

    // 3. Subsequent third window does not re-trigger promotion.
    assert_eq!(
        mgr.on_window_shown_at(
            0xB03,
            9999,
            Some(r"C:\IDE\idea64.exe"),
            None,
            0x010,
            t0 + Duration::from_millis(1000),
        ),
        None
    );
}

#[test]
fn splash_grace_expires_after_window_without_secondary_window() {
    let mgr = LaunchTransactionManager::new();
    let t0 = Instant::now();
    let tx = mgr.begin_at(
        vec![r"C:\Tools\tool.exe".into()],
        HashSet::new(),
        0x010,
        DEFAULT_LAUNCH_TX_TTL,
        t0,
    );
    assert!(mgr.attach_pid_at(tx, 5150, t0));
    assert!(
        mgr.on_window_shown_at(
            0xC01,
            5150,
            Some(r"C:\Tools\tool.exe"),
            None,
            0x010,
            t0 + Duration::from_millis(100),
        )
        .is_some()
    );
    // After 1.2s grace window elapses, second window is NOT promoted.
    assert_eq!(
        mgr.on_window_shown_at(
            0xC02,
            5150,
            Some(r"C:\Tools\tool.exe"),
            None,
            0x010,
            t0 + Duration::from_millis(100) + SPLASH_GRACE_WINDOW,
        ),
        None
    );
}

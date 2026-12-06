#[test]
fn format_macos_datetime_produces_expected_string() {
    assert_eq!(
        format_macos_datetime(11, 25, 3, 9, 10),
        "11月25日 周三 09:10"
    );
    assert_eq!(
        format_macos_datetime(1, 5, 0, 23, 5),
        "1月5日 周日 23:05"
    );
    assert_eq!(
        format_macos_datetime_parts(11, 26, 4, 10, 31, true),
        "11月26日 周四 10:31"
    );
    assert_eq!(
        format_macos_datetime_parts(11, 26, 4, 10, 31, false),
        "Thu Nov 26  10:31"
    );

    let live_zh = format_macos_datetime_localized(true);
    let live_en = format_macos_datetime_localized(false);
    assert!(live_zh.contains('月') && live_zh.contains('日') && live_zh.contains(':'));
    assert!(live_en.contains("  ") && live_en.contains(':'));
    let _ = detect_system_locale_is_zh();
}


#[test]
fn system_status_query_succeeds() {
    let status = get_system_status();
    assert!(status.memory_total_mb > 0);
    assert!(status.memory_load_percent <= 100);
    assert!(!status.formatted_datetime.is_empty());
    if let Some(pct) = status.battery_percent {
        assert!(pct <= 100);
    }
    if let Some(vol) = status.volume_percent {
        assert!(vol <= 100);
    }
}

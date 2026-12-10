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
    assert_eq!(
        format_macos_datetime_parts_for_locale(11, 26, 4, 10, 31, SystemLocale::ZhTw),
        "11月26日 週四 10:31"
    );
    assert_eq!(
        format_macos_datetime_parts_for_locale(11, 26, 4, 10, 31, SystemLocale::ZhHk),
        "11月26日 週四 10:31"
    );
    assert_eq!(
        format_macos_datetime_parts_for_locale(1, 5, 0, 23, 5, SystemLocale::ZhTw),
        "1月5日 週日 23:05"
    );

    let live_zh = format_macos_datetime_localized(true);
    let live_zh_tw = format_macos_datetime_for_locale(SystemLocale::ZhTw);
    let live_zh_hk = format_macos_datetime_for_locale(SystemLocale::ZhHk);
    let live_en = format_macos_datetime_localized(false);
    assert!(live_zh.contains('月') && live_zh.contains('日') && live_zh.contains(':'));
    assert!(
        live_zh_tw.contains('月')
            && live_zh_tw.contains('日')
            && live_zh_tw.contains('週')
            && live_zh_tw.contains(':')
    );
    assert!(
        live_zh_hk.contains('月')
            && live_zh_hk.contains('日')
            && live_zh_hk.contains('週')
            && live_zh_hk.contains(':')
    );
    assert!(live_en.contains("  ") && live_en.contains(':'));
    let _ = detect_system_locale_is_zh();
    let _ = detect_system_locale();
}

#[test]
fn system_locale_lang_id_and_code_parsing() {
    assert_eq!(SystemLocale::from_win32_lang_id(0x0404), SystemLocale::ZhTw);
    assert_eq!(SystemLocale::from_win32_lang_id(0x0C04), SystemLocale::ZhHk);
    assert_eq!(SystemLocale::from_win32_lang_id(0x1404), SystemLocale::ZhHk);
    assert_eq!(SystemLocale::from_win32_lang_id(0x7C04), SystemLocale::ZhTw);
    assert_eq!(SystemLocale::from_win32_lang_id(0x0804), SystemLocale::ZhCn);
    assert_eq!(SystemLocale::from_win32_lang_id(0x1004), SystemLocale::ZhCn);
    assert_eq!(SystemLocale::from_win32_lang_id(0x0409), SystemLocale::EnUs);

    assert_eq!(SystemLocale::from_code("zh-TW"), Some(SystemLocale::ZhTw));
    assert_eq!(SystemLocale::from_code("zh_HK"), Some(SystemLocale::ZhHk));
    assert_eq!(SystemLocale::from_code("zh-MO"), Some(SystemLocale::ZhHk));
    assert_eq!(SystemLocale::from_code("zh-Hant"), Some(SystemLocale::ZhTw));
    assert_eq!(SystemLocale::from_code("zh"), Some(SystemLocale::ZhCn));
    assert_eq!(SystemLocale::from_code("zh-CN"), Some(SystemLocale::ZhCn));
    assert_eq!(SystemLocale::from_code("en"), Some(SystemLocale::EnUs));
    assert_eq!(SystemLocale::from_code("en-US"), Some(SystemLocale::EnUs));
    assert_eq!(SystemLocale::ZhCn.code(), "zh-CN");
    assert_eq!(SystemLocale::ZhTw.code(), "zh-TW");
    assert_eq!(SystemLocale::ZhHk.code(), "zh-HK");
    assert_eq!(SystemLocale::EnUs.code(), "en-US");
    assert!(SystemLocale::ZhTw.is_chinese());
    assert!(SystemLocale::ZhHk.is_chinese());
    assert!(SystemLocale::ZhCn.is_chinese());
    assert!(!SystemLocale::EnUs.is_chinese());
}

#[test]
fn bcp47_negotiation_and_mui_preferred_languages() {
    use super::system_status::parse_multi_sz_utf16;

    assert_eq!(
        SystemLocale::negotiate_bcp47_list(&["ja-JP", "zh-Hant-MO", "en-US"]),
        Some(SystemLocale::ZhHk)
    );
    assert_eq!(
        SystemLocale::negotiate_bcp47_list(&["fr-FR", "zh-Hant", "en-US"]),
        Some(SystemLocale::ZhTw)
    );
    assert_eq!(
        SystemLocale::negotiate_bcp47_list(&["de-DE", "en-GB"]),
        Some(SystemLocale::EnUs)
    );
    assert_eq!(
        SystemLocale::negotiate_bcp47_list(&["fr-FR", "ja-JP"]),
        None
    );

    let utf16: Vec<u16> = "zh-Hant-HK\0en-US\0\0"
        .encode_utf16()
        .collect();
    assert_eq!(parse_multi_sz_utf16(&utf16), vec!["zh-Hant-HK", "en-US"]);
    assert!(parse_multi_sz_utf16(&[0, 0]).is_empty());

    let preferred = query_user_preferred_ui_languages();
    assert!(
        !preferred.is_empty(),
        "Windows GetUserPreferredUILanguages must return at least one tag"
    );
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

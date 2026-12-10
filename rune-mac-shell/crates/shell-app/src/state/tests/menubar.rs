use super::*;

#[test]
fn wallpaper_top_strip_luma_and_hysteresis_adapt_menubar_polarity() {
    // 10x10 top-down BGRA image: bright white top 2 rows, dark bottom 8 rows.
    let mut bgra = vec![0u8; 10 * 10 * 4];
    for row in 0..2 {
        for col in 0..10 {
            let off = (row * 10 + col) * 4;
            bgra[off] = 240;
            bgra[off + 1] = 240;
            bgra[off + 2] = 240;
            bgra[off + 3] = 255;
        }
    }
    let top_luma = compute_wallpaper_top_strip_luma(&bgra, 10, 10).expect("top strip luma");
    let bot_luma =
        compute_wallpaper_bottom_strip_luma(&bgra, 10, 10).expect("bottom strip luma");
    assert!(top_luma > 0.90);
    assert!(bot_luma < 0.05);

    // Hysteresis (`> 0.56` turns light on, `<= 0.48` turns off, deadband preserves prior).
    let mut mb = MenuBarState::default();
    assert!(!mb.light_wallpaper_top);
    assert!(!mb.update_wallpaper_top_contrast_for_luma(0.52));
    assert!(mb.update_wallpaper_top_contrast_for_luma(top_luma));
    assert!(mb.update_wallpaper_top_contrast_for_luma(0.52));
    assert!(!mb.update_wallpaper_top_contrast_for_luma(0.45));
}

#[test]
fn format_menubar_network_tooltip_covers_dual_stack_zh_and_en_states() {
    let mut net = crate::os_services::NetworkStatusSnapshot {
        has_wifi_adapter: true,
        wifi_radio_on: true,
        wifi_connected: true,
        ssid: Some("Studio-5G".into()),
        ..Default::default()
    };
    let mut eth = crate::os_services::EthernetStatusSnapshot {
        any_connected: true,
        primary_speed_bps: Some(2_500_000_000),
        ..Default::default()
    };

    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
        "无线：Studio-5G · 有线 2.5 Gbps"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhTw, &net, &eth),
        "無線：Studio-5G · 有線 2.5 Gbps"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhHk, &net, &eth),
        "無線：Studio-5G · 有線 2.5 Gbps"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
        "Wi-Fi: Studio-5G · Wired 2.5 Gbps"
    );

    // Wired only
    net.wifi_connected = false;
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
        "有线网络：已连接 · 2.5 Gbps"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhTw, &net, &eth),
        "有線網路：已連線 · 2.5 Gbps"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhHk, &net, &eth),
        "有線網絡：已連接 · 2.5 Gbps"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
        "Wired: Connected · 2.5 Gbps"
    );

    // Wi-Fi only (no internet)
    eth.any_connected = false;
    net.wifi_connected = true;
    net.link_state = crate::os_services::NetworkLinkState::NoInternet(80);
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
        "无线网络：Studio-5G（无互联网）"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhTw, &net, &eth),
        "無線網路：Studio-5G（無網際網路）"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhHk, &net, &eth),
        "無線網絡：Studio-5G（無互聯網）"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
        "Wi-Fi: Studio-5G (No Internet)"
    );

    // Disconnected with Wi-Fi radio off
    net.wifi_connected = false;
    net.wifi_radio_on = false;
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
        "网络：未连接（无线已关闭）"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhTw, &net, &eth),
        "網路：未連線（無線已關閉）"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::ZhHk, &net, &eth),
        "網絡：未連接（無線已關閉）"
    );
    assert_eq!(
        format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
        "Network: Not Connected (Wi-Fi Off)"
    );
}


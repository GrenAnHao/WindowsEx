use super::*;

#[test]
fn profile_xml_writes_hex_and_escaped_name_camel_case_passphrase_and_wipes_buffers() {
    // 1. SSID with spaces, XML special chars & Emoji UTF-8 bytes
    let ssid = "Café <My & \"WiFi\"> 🚀";
    let raw_ssid = ssid.as_bytes();
    let expected_hex: String = raw_ssid.iter().map(|b| format!("{b:02X}")).collect();

    let mut secret_buf = b"P@ss<&>Word2026".to_vec();
    let mut xml_wide = build_personal_profile_xml_wide_and_wipe_key(
        ssid,
        raw_ssid,
        WifiSecurity::Wpa2 { tkip: false },
        &mut secret_buf,
        true,
    )
    .expect("WPA2 profile XML should build");

    // Secret input buffer MUST be completely wiped to 0x00 immediately after XML generation.
    assert!(
        secret_buf.iter().all(|&b| b == 0),
        "password buffer must be completely zeroed after XML build"
    );

    let xml = utf16_slice_to_string(&xml_wide);
    assert!(
        xml.contains(&format!("<hex>{expected_hex}</hex>")),
        "XML must contain exact uppercase <hex>: {xml}"
    );
    assert!(
        xml.contains("<name>Café &lt;My &amp; &quot;WiFi&quot;&gt; 🚀</name>"),
        "XML must contain escaped <name>: {xml}"
    );
    assert!(
        xml.contains("<keyType>passPhrase</keyType>"),
        "WPA2 passphrase MUST use exact camelCase passPhrase: {xml}"
    );
    assert!(
        !xml.contains("<keyType>passphrase</keyType>"),
        "lowercase 'passphrase' is strictly forbidden"
    );
    assert!(
        xml.contains("<keyMaterial>P@ss&lt;&amp;&gt;Word2026</keyMaterial>"),
        "keyMaterial must be XML-escaped"
    );
    assert!(xml.contains("<nonBroadcast>true</nonBroadcast>"));

    // Zeroize UTF-16 XML buffer and assert every element is zeroed.
    zeroize_utf16(&mut xml_wide);
    assert!(
        xml_wide.iter().all(|&w| w == 0),
        "UTF-16 XML buffer must be completely zeroed after WlanSetProfile"
    );

    // 2. WPA3 passphrase uses camelCase passPhrase; 64-hex key uses networkKey.
    let wpa3_xml = build_personal_profile_xml(
        "Studio5G",
        b"Studio5G",
        WifiSecurity::Wpa3,
        "MyStrongPass123",
        false,
    )
    .expect("WPA3 passphrase valid");
    assert!(wpa3_xml.contains("<authentication>WPA3SAE</authentication>"));
    assert!(wpa3_xml.contains("<keyType>passPhrase</keyType>"));

    let hex64 = "a1b2c3d4".repeat(8);
    let hex_xml = build_personal_profile_xml(
        "HexNet",
        b"HexNet",
        WifiSecurity::Wpa2 { tkip: false },
        &hex64,
        false,
    )
    .expect("64-char hex networkKey valid");
    assert!(hex_xml.contains("<keyType>networkKey</keyType>"));
    let wpa3_hex_xml =
        build_personal_profile_xml("HexNet3", b"HexNet3", WifiSecurity::Wpa3, &hex64, false)
            .expect("WPA3 64-char hex networkKey valid");
    assert!(wpa3_hex_xml.contains("<keyType>networkKey</keyType>"));

    // Invalid keys rejected locally before touching Windows.
    assert!(
        WifiSecurity::Wpa2 { tkip: false }
            .validate_key_type("short7!")
            .is_err()
    );
    assert!(
        WifiSecurity::Wpa2 { tkip: false }
            .validate_key_type("非ASCII密码123")
            .is_err()
    );
    assert_eq!(WifiSecurity::Open.validate_key_type(""), Ok(""));
    assert_eq!(WifiSecurity::Owe.validate_key_type(""), Ok(""));

    // 3. 802.1X PEAP-MSCHAPv2 XML & credential buffer zeroization
    let eap_profile =
        build_eap_peap_profile_xml("CorpWiFi", b"CorpWiFi", WifiEnterpriseAuth::Wpa2, false);
    assert!(eap_profile.contains("<useOneX>true</useOneX>"));
    assert!(eap_profile.contains("<eapCommon:Type>25</eapCommon:Type>"));
    assert!(eap_profile.contains("<baseEap:Type>26</baseEap:Type>"));
    assert!(eap_profile.contains(
        "<msPeap:DisableUserPromptForServerValidation>true</msPeap:DisableUserPromptForServerValidation>"
    ));
    assert!(eap_profile.contains("<hex>436F727057694669</hex>"));

    let mut eap_pass = b"Secret&Pass<1>".to_vec();
    let mut eap_creds_wide =
        build_eap_user_xml_wide_and_wipe_password(r"ACME\alice<1>", &mut eap_pass)
            .expect("EAP creds XML");
    assert!(eap_pass.iter().all(|&b| b == 0));
    let eap_creds = utf16_slice_to_string(&eap_creds_wide);
    assert!(eap_creds.contains("<MsChapV2:LogonDomain>ACME</MsChapV2:LogonDomain>"));
    assert!(eap_creds.contains("<MsChapV2:Username>alice&lt;1&gt;</MsChapV2:Username>"));
    assert!(eap_creds.contains("<MsChapV2:Password>Secret&amp;Pass&lt;1&gt;</MsChapV2:Password>"));
    zeroize_utf16(&mut eap_creds_wide);
    assert!(eap_creds_wide.iter().all(|&w| w == 0));
}

#[test]
fn win11_24h2_location_denied_keeps_wifi_100_never_offline_or_cable() {
    // Simulate Win11 24H2+ where WlanEnumInterfaces sees `wlan_interface_state_connected`,
    // WlanQueryInterface(current_connection) fails with ERROR_ACCESS_DENIED (None), and
    // GetNetworkConnectivityHint reports internet access -> MUST be Wifi(100) (3 bars)!
    let degraded = classify_network_link_state(true, None, true);
    assert_eq!(degraded, NetworkLinkState::Wifi(100));
    assert_eq!(degraded.arcs_lit(), Some(3));
    assert_ne!(degraded, NetworkLinkState::Offline);
    assert_ne!(degraded, NetworkLinkState::Cable);

    // Connected Wi-Fi without location permission AND without internet -> NoInternet(100)
    assert_eq!(
        classify_network_link_state(true, None, false),
        NetworkLinkState::NoInternet(100)
    );

    // Exact arc thresholds: >=67 => 3, >=34 => 2, <34 => 1
    assert_eq!(NetworkLinkState::wifi_arcs_lit(100), 3);
    assert_eq!(NetworkLinkState::wifi_arcs_lit(67), 3);
    assert_eq!(NetworkLinkState::wifi_arcs_lit(66), 2);
    assert_eq!(NetworkLinkState::wifi_arcs_lit(34), 2);
    assert_eq!(NetworkLinkState::wifi_arcs_lit(33), 1);
    assert_eq!(NetworkLinkState::wifi_arcs_lit(0), 1);

    // Ethernet vs Offline when no Wi-Fi interface is connected
    assert_eq!(
        classify_network_link_state(false, None, true),
        NetworkLinkState::Cable
    );
    assert_eq!(
        classify_network_link_state(false, None, false),
        NetworkLinkState::Offline
    );
}

#[test]
fn scan_merge_dedups_saved_records_and_pins_hidden_connected_ssid_at_top() {
    let mk = |ssid: &str, q: u8, connected: bool, profile: Option<&str>| WifiNetworkEntry {
        ssid: ssid.to_string(),
        raw_ssid: ssid.as_bytes().to_vec(),
        signal_quality: q,
        connected,
        profile_name: profile.map(str::to_string),
        secured: true,
        security: Some(WifiSecurity::Wpa2 { tkip: false }),
        enterprise: None,
        phy_generation: "Wi-Fi 6".to_string(),
        adapter_guid_u128: 1,
    };

    let raw = vec![
        mk("Home5G", 45, false, Some("Home5G")),
        mk("Home5G", 88, false, None),
        mk("", 99, false, None),
        mk("Office", 72, false, None),
    ];
    let hidden_conn = WifiConnectionDetails {
        ssid: "HiddenLab".to_string(),
        raw_ssid: b"HiddenLab".to_vec(),
        signal_quality: 61,
        rx_mbps: 866,
        tx_mbps: 866,
        phy_generation: "Wi-Fi 6".to_string(),
        security: Some(WifiSecurity::Wpa3),
        enterprise: None,
    };

    let merged = merge_and_sort_wifi_networks(raw, Some((&hidden_conn, 42)));
    assert_eq!(merged.len(), 3);
    // Hidden connected network pinned first
    assert_eq!(merged[0].ssid, "HiddenLab");
    assert!(merged[0].connected);
    assert_eq!(merged[0].signal_quality, 61);
    // Home5G merged with max signal (88) AND retained saved profile
    assert_eq!(merged[1].ssid, "Home5G");
    assert_eq!(merged[1].signal_quality, 88);
    assert_eq!(merged[1].profile_name.as_deref(), Some("Home5G"));
    assert_eq!(merged[2].ssid, "Office");
}

#[test]
fn live_wifi_summary_and_single_flight_are_safe() {
    let g = try_acquire_wifi_refresh_guard().expect("acquire wifi guard");
    assert!(try_acquire_wifi_refresh_guard().is_none());
    drop(g);
    let _summary = read_wifi_summary();
}

//! Microsoft `WLANProfile` v1 & EAP-PEAP XML generation with immediate secret buffer zeroization.

use std::sync::atomic::{Ordering, compiler_fence};

use super::client::to_wide_nul;
use super::types::{WifiEnterpriseAuth, WifiSecurity};

/// Immediately zeroes a byte slice in place with a compiler fence so the optimizer cannot elide it.
#[inline]
pub fn zeroize_bytes(buf: &mut [u8]) {
    buf.fill(0);
    compiler_fence(Ordering::SeqCst);
}

/// Immediately zeroes a UTF-16 buffer in place with a compiler fence so passwords never linger in memory.
#[inline]
pub fn zeroize_utf16(buf: &mut [u16]) {
    buf.fill(0);
    compiler_fence(Ordering::SeqCst);
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn encode_ssid_hex_upper(raw_ssid: &[u8]) -> String {
    let mut hex = String::with_capacity(raw_ssid.len() * 2);
    for &b in raw_ssid {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02X}");
    }
    hex
}

/// Generates a Microsoft `WLANProfile` v1 XML document containing BOTH `<hex>` (raw uppercase
/// SSID bytes) and XML-escaped `<name>`, with exact camelCase `<keyType>passPhrase</keyType>`
/// or `<keyType>networkKey</keyType>`.
pub fn build_personal_profile_xml(
    ssid: &str,
    raw_ssid: &[u8],
    sec: WifiSecurity,
    key: &str,
    hidden: bool,
) -> Result<String, String> {
    let key_type = sec.validate_key_type(key)?;
    let hex = encode_ssid_hex_upper(raw_ssid);
    let escaped_name = xml_escape(ssid);
    let (auth, enc) = sec.xml_auth_and_enc();
    let hidden_tag = if hidden {
        "<nonBroadcast>true</nonBroadcast>"
    } else {
        ""
    };
    let shared_key = if sec.needs_key() {
        let key_idx = if matches!(sec, WifiSecurity::Wep { .. }) {
            "<keyIndex>0</keyIndex>"
        } else {
            ""
        };
        format!(
            "<sharedKey><keyType>{key_type}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>{key_idx}",
            xml_escape(key)
        )
    } else {
        String::new()
    };

    Ok(format!(
        r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{escaped_name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{escaped_name}</name></SSID>{hidden_tag}</SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{enc}</encryption><useOneX>false</useOneX></authEncryption>{shared_key}</security></MSM></WLANProfile>"#
    ))
}

/// Builds a UTF-16 NUL-terminated personal `WLANProfile` XML buffer and **immediately zeroes**
/// `key_bytes` in place before returning. Callers MUST call [`zeroize_utf16`] on the returned
/// buffer immediately after passing it to `WlanSetProfile`.
pub fn build_personal_profile_xml_wide_and_wipe_key(
    ssid: &str,
    raw_ssid: &[u8],
    sec: WifiSecurity,
    key_bytes: &mut [u8],
    hidden: bool,
) -> Result<Vec<u16>, String> {
    let key_str = std::str::from_utf8(key_bytes)
        .map_err(|_| "密钥包含非法 UTF-8 字符".to_string())
        .map(str::to_string);
    let xml_res = match key_str {
        Ok(mut key_owned) => {
            let res = build_personal_profile_xml(ssid, raw_ssid, sec, &key_owned, hidden);
            unsafe {
                zeroize_bytes(key_owned.as_bytes_mut());
            }
            res
        }
        Err(e) => Err(e),
    };
    zeroize_bytes(key_bytes);

    let mut xml = xml_res?;
    let wide = to_wide_nul(&xml);
    unsafe {
        zeroize_bytes(xml.as_bytes_mut());
    }
    Ok(wide)
}

/// Builds an 802.1X Enterprise `WLANProfile` v1 XML document using PEAP (Type 25) + inner
/// MSCHAPv2 (Type 26) with `DisableUserPromptForServerValidation = true`.
pub fn build_eap_peap_profile_xml(
    ssid: &str,
    raw_ssid: &[u8],
    auth: WifiEnterpriseAuth,
    hidden: bool,
) -> String {
    let hex = encode_ssid_hex_upper(raw_ssid);
    let escaped_name = xml_escape(ssid);
    let auth_str = auth.xml_auth();
    let enc_str = auth.xml_enc();
    let hidden_tag = if hidden {
        "<nonBroadcast>true</nonBroadcast>"
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{escaped_name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{escaped_name}</name></SSID>{hidden_tag}</SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption><authentication>{auth_str}</authentication><encryption>{enc_str}</encryption><useOneX>true</useOneX></authEncryption><OneX xmlns="http://www.microsoft.com/networking/OneX/v1"><authMode>user</authMode><EAPConfig><EapHostConfig xmlns="http://www.microsoft.com/provisioning/EapHostConfig" xmlns:eapCommon="http://www.microsoft.com/provisioning/EapCommon" xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapConnectionPropertiesV1"><EapMethod><eapCommon:Type>25</eapCommon:Type><eapCommon:AuthorId>0</eapCommon:AuthorId></EapMethod><Config xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapConnectionPropertiesV1" xmlns:msPeap="http://www.microsoft.com/provisioning/MsPeapConnectionPropertiesV1" xmlns:msChapV2="http://www.microsoft.com/provisioning/MsChapV2ConnectionPropertiesV1"><baseEap:Eap><baseEap:Type>25</baseEap:Type><msPeap:EapType><msPeap:ServerValidation><msPeap:DisableUserPromptForServerValidation>true</msPeap:DisableUserPromptForServerValidation><msPeap:ServerNames></msPeap:ServerNames></msPeap:ServerValidation><msPeap:FastReconnect>true</msPeap:FastReconnect><msPeap:InnerEapOptional>false</msPeap:InnerEapOptional><baseEap:Eap><baseEap:Type>26</baseEap:Type><msChapV2:EapType><msChapV2:UseWinLogonCredentials>false</msChapV2:UseWinLogonCredentials></msChapV2:EapType></baseEap:Eap><msPeap:EnableQuarantineChecks>false</msPeap:EnableQuarantineChecks><msPeap:RequireCryptoBinding>false</msPeap:RequireCryptoBinding><msPeap:PeapExtensions/></msPeap:EapType></baseEap:Eap></Config></EapHostConfig></EAPConfig></OneX></security></MSM></WLANProfile>"#
    )
}

/// Builds per-user 802.1X PEAP-MSCHAPv2 credentials XML, splitting `domain\user` automatically
/// and escaping every XML field.
pub fn build_eap_peap_user_xml(user: &str, password: &str) -> String {
    let (domain, username) = user.split_once('\\').unwrap_or(("", user));
    let d = xml_escape(domain);
    let u = xml_escape(username);
    let p = xml_escape(password);
    format!(
        r#"<?xml version="1.0"?><EapHostUserCredentials xmlns="http://www.microsoft.com/provisioning/EapHostUserCredentials" xmlns:eapCommon="http://www.microsoft.com/provisioning/EapCommon" xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapMethodUserCredentials"><EapMethod><eapCommon:Type>25</eapCommon:Type><eapCommon:AuthorId>0</eapCommon:AuthorId></EapMethod><Credentials xmlns:eapUser="http://www.microsoft.com/provisioning/EapUserPropertiesV1" xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapUserPropertiesV1" xmlns:MsPeap="http://www.microsoft.com/provisioning/MsPeapUserPropertiesV1" xmlns:MsChapV2="http://www.microsoft.com/provisioning/MsChapV2UserPropertiesV1"><baseEap:Eap><baseEap:Type>25</baseEap:Type><MsPeap:EapType><baseEap:Eap><baseEap:Type>26</baseEap:Type><MsChapV2:EapType><MsChapV2:Username>{u}</MsChapV2:Username><MsChapV2:Password>{p}</MsChapV2:Password><MsChapV2:LogonDomain>{d}</MsChapV2:LogonDomain></MsChapV2:EapType></baseEap:Eap></MsPeap:EapType></baseEap:Eap></Credentials></EapHostUserCredentials>"#
    )
}

/// Builds a UTF-16 NUL-terminated EAP user credentials XML buffer and immediately wipes
/// `password_bytes` in place.
pub fn build_eap_user_xml_wide_and_wipe_password(
    user: &str,
    password_bytes: &mut [u8],
) -> Result<Vec<u16>, String> {
    let pass_res = std::str::from_utf8(password_bytes)
        .map_err(|_| "密码包含非法 UTF-8 字符".to_string())
        .map(str::to_string);
    let xml_res = match pass_res {
        Ok(mut pass_owned) => {
            let xml = build_eap_peap_user_xml(user, &pass_owned);
            unsafe {
                zeroize_bytes(pass_owned.as_bytes_mut());
            }
            Ok(xml)
        }
        Err(e) => Err(e),
    };
    zeroize_bytes(password_bytes);

    let mut xml = xml_res?;
    let wide = to_wide_nul(&xml);
    unsafe {
        zeroize_bytes(xml.as_bytes_mut());
    }
    Ok(wide)
}

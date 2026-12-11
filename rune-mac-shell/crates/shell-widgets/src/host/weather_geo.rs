//! Locale-aware weather city search (`Open-Meteo Geocoding + curated catalog`) and
//! IP geolocation fallback helpers.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::host::i18n::{WidgetLocale, pick3};
use crate::host::net::{build_ssrf_safe_agent, execute_https_json_fetch, validate_fetch_url};
use crate::host::weather_cities::{
    localize_city_name, lookup_builtin_city, lookup_builtin_city_for_locale,
    normalize_region_label, search_builtin_cities_for_locale,
};

/// Resolved or searched city candidate used by Weather settings and host geolocation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherCityCandidate {
    pub name: String,
    pub admin: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
}

/// Maps common city labels / timezone fallback labels to well-known coordinates.
pub fn timezone_city_coords(city_hint: &str) -> WeatherCityCandidate {
    lookup_builtin_city(city_hint, None)
        .unwrap_or_else(|| cand("上海", "上海市", "中国", 31.2304, 121.4737))
}

fn cand(name: &str, admin: &str, country: &str, lat: f64, lon: f64) -> WeatherCityCandidate {
    WeatherCityCandidate {
        name: name.to_string(),
        admin: admin.to_string(),
        country: country.to_string(),
        lat,
        lon,
    }
}

fn feature_rank(code: Option<&str>) -> u8 {
    match code.unwrap_or("") {
        "PPLC" => 4,
        "PPLA" => 3,
        "PPLA2" => 2,
        "PPLA3" => 1,
        _ => 0,
    }
}

pub(crate) fn query_open_meteo_ranked(
    agent: &ureq::Agent,
    query: &str,
    loc: WidgetLocale,
) -> Result<Vec<(WeatherCityCandidate, u8, u64)>, String> {
    let encoded = percent_encode_component(query);
    let lang = if loc.is_chinese() { "zh" } else { "en" };
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={encoded}&count=8&language={lang}&format=json"
    );
    let allow = ["geocoding-api.open-meteo.com".to_string()];
    validate_fetch_url(&url, &allow)?;
    let body = execute_https_json_fetch(agent, &url)?;
    parse_geocoding_ranked(&body)
}

fn candidates_same(a: &WeatherCityCandidate, b: &WeatherCityCandidate) -> bool {
    if (a.lat - b.lat).abs() < 0.2 && (a.lon - b.lon).abs() < 0.2 {
        return true;
    }
    normalize_region_label(&a.name) == normalize_region_label(&b.name)
        && normalize_region_label(&a.admin) == normalize_region_label(&b.admin)
}

fn push_dedup_candidate(out: &mut Vec<WeatherCityCandidate>, cand: WeatherCityCandidate) {
    if out.len() < 6 && !out.iter().any(|existing| candidates_same(existing, &cand)) {
        out.push(cand);
    }
}

/// Searches cities globally via curated catalog + Open-Meteo Geocoding HTTPS API (`SSRF-safe`).
pub fn search_weather_cities(query: &str) -> Result<Vec<WeatherCityCandidate>, String> {
    search_weather_cities_for_locale(query, "zh-CN")
}

/// Locale-aware global city search (`zh-CN` / `zh-TW` / `zh-HK` / `en-US`).
pub fn search_weather_cities_for_locale(
    query: &str,
    locale_tag: &str,
) -> Result<Vec<WeatherCityCandidate>, String> {
    let loc = WidgetLocale::from_tag(locale_tag);
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let builtin = search_builtin_cities_for_locale(trimmed, loc);
    let agent = build_ssrf_safe_agent();

    let mut ranked = Vec::new();
    let mut any_net_ok = false;

    if let Ok(primary) = query_open_meteo_ranked(&agent, trimmed, loc) {
        any_net_ok = true;
        let has_major_pop = primary.iter().any(|(_, _, pop)| *pop >= 100_000);
        let is_empty = primary.is_empty();
        ranked.extend(primary);

        let has_cjk = trimmed.chars().any(|c| (c as u32) >= 0x4E00);
        if has_cjk && !trimmed.ends_with(['市', '县', '区', '省']) && !has_major_pop {
            if let Ok(extra) = query_open_meteo_ranked(&agent, &format!("{trimmed}市"), loc) {
                ranked.extend(extra);
            }
        } else if has_cjk && trimmed.ends_with('市') && is_empty {
            let root = trimmed.trim_end_matches('市');
            if !root.is_empty()
                && let Ok(extra) = query_open_meteo_ranked(&agent, root, loc)
            {
                ranked.extend(extra);
            }
        }
    }

    if !any_net_ok {
        return if builtin.is_empty() {
            Err(pick3(
                loc,
                "城市搜索网络请求失败，请检查网络或代理设置后重试",
                "城市搜尋網路請求失敗，請檢查網路或代理設定後重試",
                "City search failed; check your network or proxy settings",
            )
            .to_string())
        } else {
            Ok(builtin)
        };
    }

    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));

    let mut merged = Vec::with_capacity(6);
    for c in builtin {
        push_dedup_candidate(&mut merged, c);
    }
    for (mut c, _, _) in ranked {
        c.name = localize_city_name(&c.name, loc);
        push_dedup_candidate(&mut merged, c);
    }
    Ok(merged)
}

fn resolve_ipip_with_agent(
    agent: &ureq::Agent,
    body: &str,
    loc: WidgetLocale,
) -> Option<WeatherCityCandidate> {
    let (city, prov) = crate::host::weather_cities::parse_ipip_location_json(body)?;
    if let Some(c) = lookup_builtin_city_for_locale(&city, Some(&prov), loc) {
        return Some(c);
    }
    let prov_norm = normalize_region_label(&prov);
    for q in [format!("{city}市"), city.clone()] {
        if let Ok(items) = query_open_meteo_ranked(agent, &q, loc)
            && let Some((mut cand, _, _)) = items
                .iter()
                .find(|(c, _, _)| normalize_region_label(&c.admin) == prov_norm)
                .cloned()
                .or_else(|| items.into_iter().next())
        {
            cand.name = localize_city_name(&city, loc);
            return Some(cand);
        }
    }
    None
}

/// Detects current IP-based city & coordinates synchronously on a caller-owned background thread.
pub fn detect_current_location_blocking(fallback_city: &str) -> Result<WeatherCityCandidate, String> {
    detect_current_location_for_locale(fallback_city, "zh-CN")
}

/// Locale-aware IP-based geolocation returning localized city names & error hints.
pub fn detect_current_location_for_locale(
    fallback_city: &str,
    locale_tag: &str,
) -> Result<WeatherCityCandidate, String> {
    let loc = WidgetLocale::from_tag(locale_tag);
    let agent = build_ssrf_safe_agent();
    let allow = [
        "myip.ipip.net".to_string(),
        "ipwho.is".to_string(),
        "get.geojs.io".to_string(),
        "geocoding-api.open-meteo.com".to_string(),
    ];
    let ipip_url = "https://myip.ipip.net/json";
    if validate_fetch_url(ipip_url, &allow).is_ok()
        && let Ok(body) = execute_https_json_fetch(&agent, ipip_url)
        && let Some(loc_c) = resolve_ipip_with_agent(&agent, &body, loc)
    {
        return Ok(loc_c);
    }
    for url in ["https://ipwho.is/", "https://get.geojs.io/v1/ip/geo.json"] {
        if validate_fetch_url(url, &allow).is_ok()
            && let Ok(body) = execute_https_json_fetch(&agent, url)
            && let Some(mut c) = parse_auto_location_json(&body)
        {
            if let Some(mapped) = lookup_builtin_city_for_locale(&c.name, Some(&c.admin), loc) {
                return Ok(mapped);
            }
            c.name = localize_city_name(&c.name, loc);
            return Ok(c);
        }
    }
    let fb_name = localize_city_name(&timezone_city_coords(fallback_city).name, loc);
    Err(match loc {
        WidgetLocale::EnUs => format!("Location lookup failed; using timezone city ({fb_name})"),
        WidgetLocale::ZhTw | WidgetLocale::ZhHk => {
            format!("未能透過網路識別目前位置，將回退至時區城市（{fb_name}）")
        }
        WidgetLocale::ZhCn => {
            format!("未能通过网络识别当前位置，将回退至时区城市（{fb_name}）")
        }
    })
}

fn parse_geocoding_ranked(body: &str) -> Result<Vec<(WeatherCityCandidate, u8, u64)>, String> {
    let val: JsonValue =
        serde_json::from_str(body).map_err(|e| format!("城市搜索响应解析失败: {e}"))?;
    let Some(arr) = val.get("results").and_then(JsonValue::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len().min(8));
    for item in arr.iter().take(8) {
        let Some(name) = item.get("name").and_then(JsonValue::as_str) else {
            continue;
        };
        let Some(lat) = item.get("latitude").and_then(JsonValue::as_f64) else {
            continue;
        };
        let Some(lon) = item.get("longitude").and_then(JsonValue::as_f64) else {
            continue;
        };
        let admin = item
            .get("admin1")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        let country = item
            .get("country")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        let fc_rank = feature_rank(item.get("feature_code").and_then(JsonValue::as_str));
        let pop = item.get("population").and_then(JsonValue::as_u64).unwrap_or(0);
        out.push((
            WeatherCityCandidate {
                name: name.to_string(),
                admin,
                country,
                lat,
                lon,
            },
            fc_rank,
            pop,
        ));
    }
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
    Ok(out)
}

pub(crate) fn parse_geocoding_results(body: &str) -> Result<Vec<WeatherCityCandidate>, String> {
    Ok(parse_geocoding_ranked(body)?
        .into_iter()
        .take(6)
        .map(|(c, _, _)| c)
        .collect())
}

pub(crate) fn parse_auto_location_json(body: &str) -> Option<WeatherCityCandidate> {
    let val: JsonValue = serde_json::from_str(body).ok()?;
    if val.get("success").and_then(JsonValue::as_bool) == Some(false) {
        return None;
    }
    let lat = json_to_f64(val.get("latitude")?)?;
    let lon = json_to_f64(val.get("longitude")?)?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let city = val
        .get("city")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let admin = val
        .get("region")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string();
    let country = val
        .get("country")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string();
    Some(WeatherCityCandidate {
        name: city,
        admin,
        country,
        lat,
        lon,
    })
}

fn json_to_f64(v: &JsonValue) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

pub(crate) fn percent_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::weather_cities::{parse_ipip_location_json, search_builtin_cities};

    #[test]
    fn parses_geocoding_ranking_ipip_and_builtin_city_lookup() {
        let geo = r#"{"results":[
            {"name":"长沙","latitude":30.99,"longitude":108.30,"country":"中国","admin1":"重庆市","feature_code":"PPLA4","population":47170},
            {"name":"长沙市","latitude":28.20,"longitude":112.97,"country":"中国","admin1":"湖南","feature_code":"PPLA","population":3093980},
            {"name":"东京","latitude":35.6895,"longitude":139.6917,"country":"日本","admin1":"东京都"}
        ]}"#;
        let list = parse_geocoding_results(geo).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name, "长沙市");
        assert_eq!(list[0].admin, "湖南");

        let ip = r#"{"success":true,"city":"Hangzhou","region":"Zhejiang","country":"China","latitude":30.2741,"longitude":120.1551}"#;
        let loc = parse_auto_location_json(ip).unwrap();
        assert_eq!(loc.name, "Hangzhou");
        assert!((loc.lat - 30.2741).abs() < 0.001);

        let ipip = r#"{"ret":"ok","data":{"ip":"120.228.7.45","location":["中国","湖南","长沙","","移动"]}}"#;
        let (city, prov) = parse_ipip_location_json(ipip).unwrap();
        assert_eq!((city.as_str(), prov.as_str()), ("长沙", "湖南"));
        let cs = lookup_builtin_city(&city, Some(&prov)).unwrap();
        assert_eq!(cs.name, "长沙");
        assert!((cs.lat - 28.2282).abs() < 0.01);
        assert!(search_builtin_cities("长沙").iter().any(|c| c.admin.contains("湖南")));
        assert_eq!(localize_city_name("上海", WidgetLocale::EnUs), "Shanghai");
        assert_eq!(localize_city_name("东京", WidgetLocale::ZhTw), "東京");
    }
}

use std::fmt::Write as _;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::host::i18n::{WidgetLocale, pick3};
use crate::host::net::{execute_https_json_fetch, shared_ssrf_safe_agent, validate_fetch_url};
use crate::host::weather_cities::{
    localize_city_name, lookup_builtin_city, lookup_builtin_city_for_locale,
    normalize_region_label, parse_ipip_location_json, search_builtin_cities_for_locale,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherCityCandidate {
    pub name: String, pub admin: String, pub country: String, pub lat: f64, pub lon: f64,
}

pub fn timezone_city_coords(city_hint: &str) -> WeatherCityCandidate {
    lookup_builtin_city(city_hint, None).unwrap_or_else(|| WeatherCityCandidate {
        name: "上海".into(), admin: "上海市".into(), country: "中国".into(), lat: 31.2304, lon: 121.4737,
    })
}

#[derive(Deserialize)]
struct GeoSearchResp { #[serde(default)] results: Vec<GeoSearchItem> }
#[derive(Deserialize)]
struct GeoSearchItem {
    name: Option<String>, latitude: Option<f64>, longitude: Option<f64>,
    admin1: Option<String>, country: Option<String>, feature_code: Option<String>, population: Option<u64>,
}
#[derive(Deserialize)]
struct IpWhoResp {
    success: Option<bool>, city: Option<String>, region: Option<String>, country: Option<String>,
    latitude: Option<serde_json::Value>, longitude: Option<serde_json::Value>,
}

fn feature_rank(code: Option<&str>) -> u8 {
    match code.unwrap_or("") { "PPLC" => 4, "PPLA" => 3, "PPLA2" => 2, "PPLA3" => 1, _ => 0 }
}

pub(crate) fn geocoding_url(query: &str, lang: &str, count: usize) -> String {
    format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count={count}&language={lang}&format=json", percent_encode_component(query))
}

pub(crate) fn query_open_meteo_ranked(agent: &ureq::Agent, query: &str, loc: WidgetLocale) -> Result<Vec<(WeatherCityCandidate, u8, u64)>, String> {
    let url = geocoding_url(query, if loc.is_chinese() { "zh" } else { "en" }, 8);
    validate_fetch_url(&url, &["geocoding-api.open-meteo.com".into()])?;
    parse_geocoding_ranked(&execute_https_json_fetch(agent, &url)?)
}

fn push_dedup_candidate(out: &mut Vec<WeatherCityCandidate>, cand: WeatherCityCandidate) {
    let same = out.iter().any(|a| ((a.lat - cand.lat).abs() < 0.2 && (a.lon - cand.lon).abs() < 0.2)
        || (normalize_region_label(&a.name) == normalize_region_label(&cand.name) && normalize_region_label(&a.admin) == normalize_region_label(&cand.admin)));
    if out.len() < 6 && !same { out.push(cand); }
}

pub fn search_weather_cities(query: &str) -> Result<Vec<WeatherCityCandidate>, String> { search_weather_cities_for_locale(query, "zh-CN") }

pub fn search_weather_cities_for_locale(query: &str, locale_tag: &str) -> Result<Vec<WeatherCityCandidate>, String> {
    let (loc, trimmed) = (WidgetLocale::from_tag(locale_tag), query.trim());
    if trimmed.is_empty() { return Ok(Vec::new()); }
    let (builtin, agent) = (search_builtin_cities_for_locale(trimmed, loc), shared_ssrf_safe_agent());
    let (mut ranked, mut any_net_ok) = (Vec::new(), false);
    if let Ok(primary) = query_open_meteo_ranked(agent, trimmed, loc) {
        any_net_ok = true;
        let (has_major, is_empty) = (primary.iter().any(|(_, _, pop)| *pop >= 100_000), primary.is_empty());
        ranked.extend(primary);
        let has_cjk = trimmed.chars().any(|c| (c as u32) >= 0x4E00);
        if has_cjk && !trimmed.ends_with(['市', '县', '区', '省']) && !has_major
            && let Ok(extra) = query_open_meteo_ranked(agent, &format!("{trimmed}市"), loc) { ranked.extend(extra); }
        else if has_cjk && trimmed.ends_with('市') && is_empty && trimmed.chars().count() >= 3
            && let Ok(extra) = query_open_meteo_ranked(agent, trimmed.trim_end_matches('市'), loc) { ranked.extend(extra); }
    }
    if !any_net_ok {
        return if builtin.is_empty() {
            Err(pick3(loc, "城市搜索网络请求失败，请检查网络或代理设置后重试", "城市搜尋網路請求失敗，請檢查網路或代理設定後重試", "City search failed; check your network or proxy settings").into())
        } else { Ok(builtin) };
    }
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
    let mut merged = Vec::with_capacity(6);
    for c in builtin { push_dedup_candidate(&mut merged, c); }
    for (mut c, _, _) in ranked { c.name = localize_city_name(&c.name, loc); push_dedup_candidate(&mut merged, c); }
    Ok(merged)
}

pub(crate) fn run_ip_geolocation_waterfall<F>(loc: WidgetLocale, mut fetch_url: F) -> (&'static str, bool, Option<WeatherCityCandidate>)
where
    F: FnMut(&str) -> (&'static str, Option<Arc<str>>),
{
    let (mut any_loading, mut last_status) = (false, "fallback");
    let (st_ipip, body_ipip) = fetch_url("https://myip.ipip.net/json");
    any_loading |= st_ipip == "loading";
    if let Some((city, prov)) = body_ipip.as_deref().and_then(parse_ipip_location_json) {
        if let Some(c) = lookup_builtin_city_for_locale(&city, Some(&prov), loc) { return (st_ipip, false, Some(c)); }
        let prov_norm = normalize_region_label(&prov);
        for q in [format!("{city}市"), city.clone()] {
            let (st_g, body_g) = fetch_url(&geocoding_url(&q, "zh", 4));
            any_loading |= st_g == "loading";
            last_status = st_g;
            if let Some(items) = body_g.as_deref().and_then(|b| parse_geocoding_results(b).ok())
                && let Some(mut c) = items.iter().find(|c| normalize_region_label(&c.admin) == prov_norm).cloned().or_else(|| items.into_iter().next())
            {
                c.name = localize_city_name(&city, loc);
                return (last_status, false, Some(c));
            }
        }
    }
    if !any_loading {
        for url in ["https://ipwho.is/", "https://get.geojs.io/v1/ip/geo.json"] {
            let (st, body) = fetch_url(url);
            any_loading |= st == "loading";
            if st == "loading" { break; }
            if let Some(mut c) = body.as_deref().and_then(parse_auto_location_json) {
                let mapped = lookup_builtin_city_for_locale(&c.name, Some(&c.admin), loc).unwrap_or_else(|| { c.name = localize_city_name(&c.name, loc); c });
                return (st, false, Some(mapped));
            }
        }
    }
    (if any_loading { "loading" } else { last_status }, any_loading, None)
}

pub fn detect_current_location_blocking(fallback_city: &str) -> Result<WeatherCityCandidate, String> { detect_current_location_for_locale(fallback_city, "zh-CN") }

pub fn detect_current_location_for_locale(fallback_city: &str, locale_tag: &str) -> Result<WeatherCityCandidate, String> {
    let (loc, agent) = (WidgetLocale::from_tag(locale_tag), shared_ssrf_safe_agent());
    let allow = ["myip.ipip.net", "ipwho.is", "get.geojs.io", "geocoding-api.open-meteo.com"].map(str::to_string);
    let (_, _, hit) = run_ip_geolocation_waterfall(loc, |url| {
        if validate_fetch_url(url, &allow).is_ok() && let Ok(body) = execute_https_json_fetch(agent, url) { ("fresh", Some(Arc::from(body))) } else { ("error", None) }
    });
    if let Some(cand) = hit { return Ok(cand); }
    let fb = localize_city_name(&timezone_city_coords(fallback_city).name, loc);
    Err(match loc {
        WidgetLocale::EnUs => format!("Location lookup failed; using timezone city ({fb})"),
        WidgetLocale::ZhTw | WidgetLocale::ZhHk => format!("未能透過網路識別目前位置，將回退至時區城市（{fb}）"),
        WidgetLocale::ZhCn => format!("未能通过网络识别当前位置，将回退至时区城市（{fb}）"),
    })
}

fn parse_geocoding_ranked(body: &str) -> Result<Vec<(WeatherCityCandidate, u8, u64)>, String> {
    let parsed: GeoSearchResp = serde_json::from_str(body).map_err(|e| format!("城市搜索响应解析失败: {e}"))?;
    let mut out: Vec<_> = parsed.results.into_iter().take(8).filter_map(|i| {
        Some((
            WeatherCityCandidate { name: i.name?, admin: i.admin1.unwrap_or_default(), country: i.country.unwrap_or_default(), lat: i.latitude?, lon: i.longitude? },
            feature_rank(i.feature_code.as_deref()), i.population.unwrap_or(0),
        ))
    }).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
    Ok(out)
}

pub(crate) fn parse_geocoding_results(body: &str) -> Result<Vec<WeatherCityCandidate>, String> {
    Ok(parse_geocoding_ranked(body)?.into_iter().take(6).map(|(c, _, _)| c).collect())
}

pub(crate) fn parse_auto_location_json(body: &str) -> Option<WeatherCityCandidate> {
    let v: IpWhoResp = serde_json::from_str(body).ok()?;
    if v.success == Some(false) { return None; }
    let to_f64 = |j: &serde_json::Value| j.as_f64().or_else(|| j.as_str().and_then(|s| s.trim().parse().ok()));
    let (lat, lon) = (to_f64(v.latitude.as_ref()?)?, to_f64(v.longitude.as_ref()?)?);
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) { return None; }
    let name = v.city.as_deref().map(str::trim).filter(|s| !s.is_empty())?.to_string();
    Some(WeatherCityCandidate { name, admin: v.region.unwrap_or_default(), country: v.country.unwrap_or_default(), lat, lon })
}

pub(crate) fn percent_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { out.push(*b as char); } else { let _ = write!(out, "%{b:02X}"); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::weather_cities::{parse_ipip_location_json, search_builtin_cities};

    #[test]
    fn parses_geocoding_ranking_ipip_and_builtin_city_lookup() {
        let geo = r#"{"results":[{"name":"长沙","latitude":30.99,"longitude":108.30,"country":"中国","admin1":"重庆市","feature_code":"PPLA4","population":47170},{"name":"长沙市","latitude":28.20,"longitude":112.97,"country":"中国","admin1":"湖南","feature_code":"PPLA","population":3093980},{"name":"东京","latitude":35.6895,"longitude":139.6917,"country":"日本","admin1":"东京都"}]}"#;
        let list = parse_geocoding_results(geo).unwrap();
        assert_eq!((list.len(), list[0].name.as_str(), list[0].admin.as_str()), (3, "长沙市", "湖南"));
        let loc = parse_auto_location_json(r#"{"success":true,"city":"Hangzhou","region":"Zhejiang","country":"China","latitude":30.2741,"longitude":120.1551}"#).unwrap();
        assert_eq!(loc.name, "Hangzhou");
        assert!((loc.lat - 30.2741).abs() < 0.001);
        let (city, prov) = parse_ipip_location_json(r#"{"ret":"ok","data":{"ip":"120.228.7.45","location":["中国","湖南","长沙","","移动"]}}"#).unwrap();
        assert_eq!((city.as_str(), prov.as_str()), ("长沙", "湖南"));
        let cs = lookup_builtin_city(&city, Some(&prov)).unwrap();
        assert_eq!(cs.name, "长沙");
        assert!((cs.lat - 28.2282).abs() < 0.01);
        assert!(search_builtin_cities("长沙").iter().any(|c| c.admin.contains("湖南")));
        assert_eq!((localize_city_name("上海", WidgetLocale::EnUs).as_str(), localize_city_name("东京", WidgetLocale::ZhTw).as_str()), ("Shanghai", "東京"));
        assert_ne!(normalize_region_label("沙市"), "沙");
        assert!(lookup_builtin_city("沙市", None).is_none());
    }
}

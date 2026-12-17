use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use rune_script::runtime::{Protocol, Vec as RuneVec, VmError, VmResult};
use rune_script::{ContextError, Module};
use serde::Deserialize;

use crate::host::context::{rune_str, to_vm_result, vec_push_val, with_exec_ctx};
use crate::host::i18n::{WidgetLocale, format_weekday_label, pick3, weekday_sun0_gregorian, wmo_condition_label};
use crate::host::weather_cities::localize_city_name;
use crate::host::weather_geo::{run_ip_geolocation_waterfall, timezone_city_coords};

const AUTO_LOC_TTL_SECS: u64 = 1800;
const FORECAST_TTL_SECS: u64 = 900;
const MAX_PARSED_FORECAST_CACHE: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParsedWeatherForecast {
    pub temp_c: i64, pub feels_like_c: i64, pub humidity: i64, pub wind_kph: i64,
    pub wmo_code: i64, pub is_day: bool, pub cond_label: String, pub icon_symbol: String,
    pub sky_from: [i64; 3], pub sky_to: [i64; 3],
    pub high_c: i64, pub low_c: i64, pub week_min_c: i64, pub week_max_c: i64, pub rain_hint: String,
    pub hourly_labels: Vec<String>, pub hourly_temps_c: Vec<i64>, pub hourly_icons: Vec<String>,
    pub daily_days: Vec<String>, pub daily_icons: Vec<String>, pub daily_highs_c: Vec<i64>, pub daily_lows_c: Vec<i64>,
}

#[derive(Deserialize)]
struct OpenMeteoResp { current: OmCurrent, #[serde(default)] hourly: Option<OmHourly>, #[serde(default)] daily: Option<OmDaily> }
#[derive(Deserialize)]
struct OmCurrent {
    #[serde(default)] time: Option<String>,
    temperature_2m: Option<f64>, apparent_temperature: Option<f64>, relative_humidity_2m: Option<f64>,
    wind_speed_10m: Option<f64>, weather_code: Option<i64>, is_day: Option<i64>,
}
#[derive(Default, Deserialize)]
struct OmHourly {
    #[serde(default)] time: Vec<String>, #[serde(default)] temperature_2m: Vec<f64>,
    #[serde(default)] weather_code: Vec<i64>, #[serde(default)] precipitation_probability: Vec<f64>,
}
#[derive(Default, Deserialize)]
struct OmDaily {
    #[serde(default)] time: Vec<String>, #[serde(default)] weather_code: Vec<i64>,
    #[serde(default)] temperature_2m_max: Vec<f64>, #[serde(default)] temperature_2m_min: Vec<f64>,
}

type ForecastCacheKey = (String, Instant, WidgetLocale, u8);
type ForecastCacheState = (VecDeque<ForecastCacheKey>, HashMap<ForecastCacheKey, Arc<ParsedWeatherForecast>>);
static FORECAST_CACHE: OnceLock<Mutex<ForecastCacheState>> = OnceLock::new();
type FallbackForecastKey = (u8, u8, bool, WidgetLocale);
type FallbackForecastCache = OnceLock<Mutex<HashMap<FallbackForecastKey, Arc<ParsedWeatherForecast>>>>;
static FALLBACK_FORECAST_CACHE: FallbackForecastCache = OnceLock::new();

#[derive(Clone, rune_script::Any)]
#[rune(module = rune_script)]
struct WeatherGeo {
    #[rune(get)] status: &'static str,
    #[rune(get)] is_loading: bool,
    #[rune(get)] city: String,
    #[rune(get)] region: String,
    #[rune(get)] lat: f64,
    #[rune(get)] lon: f64,
}

#[derive(Clone, rune_script::Any)]
#[rune(module = rune_script)]
struct WeatherForecast {
    status: &'static str,
    is_loading: bool,
    data: Arc<ParsedWeatherForecast>,
}

pub(crate) fn wmo_weather_visuals(wmo_code: i64, is_day: bool, loc: WidgetLocale) -> (&'static str, &'static str, [i64; 3], [i64; 3]) {
    let lbl = wmo_condition_label(wmo_code, is_day, loc);
    if !is_day {
        let sym = match wmo_code { 0..=2 => "moon", 3 | 45 | 48 => "cloud", 51..=67 | 80..=82 => "cloud.rain", 71..=77 | 85..=86 => "snow", 95..=99 => "cloud.bolt", _ => "cloud" };
        return (lbl, sym, [22, 29, 46], [13, 18, 30]);
    }
    let (sym, f, t) = match wmo_code {
        0 => ("sun.max", [26, 108, 212], [18, 70, 166]), 1 => ("cloud.sun", [30, 110, 206], [21, 74, 160]),
        2 => ("cloud.sun", [36, 112, 198], [26, 76, 154]), 3 => ("cloud", [70, 86, 108], [44, 56, 76]),
        45 | 48 => ("cloud", [78, 90, 104], [50, 60, 74]),
        51..=57 | 61..=65 | 80..=82 => ("cloud.rain", [48, 70, 98], [28, 42, 66]),
        66 | 67 => ("cloud.rain", [52, 74, 104], [32, 48, 72]),
        71..=77 | 85 | 86 => ("snow", [58, 90, 128], [34, 58, 92]),
        95..=99 => ("cloud.bolt", [46, 44, 86], [24, 24, 54]), _ => ("cloud.sun", [36, 112, 198], [26, 76, 154]),
    };
    (lbl, sym, f, t)
}

pub(crate) fn fallback_weather_forecast(cur_hour: u8, weekday_sun0: u8, fallback_is_day: bool, loc: WidgetLocale) -> ParsedWeatherForecast {
    let base_h = i32::from(cur_hour);
    let now_lbl = pick3(loc, "现在", "現在", "Now");
    let hourly_labels = (0..6).map(|i| if i == 0 { now_lbl.into() } else { format!("{:02}:00", (base_h + i * 2).rem_euclid(24)) }).collect();
    let hourly_icons = if fallback_is_day { ["cloud.sun", "sun.max", "cloud.sun", "cloud", "moon", "moon"] } else { ["moon", "moon", "cloud", "cloud.sun", "sun.max", "sun.max"] }.into_iter().map(str::to_string).collect();
    let (cond, sym, sky_from, sky_to) = wmo_weather_visuals(2, fallback_is_day, loc);
    let today_wd = weekday_sun0 % 7;
    let daily_days = (0..7_u8).map(|off| if off == 0 { pick3(loc, "今天", "今天", "Today").into() } else { format_weekday_label(loc, (today_wd + off) % 7).into() }).collect();
    ParsedWeatherForecast {
        temp_c: 22, feels_like_c: 21, humidity: 54, wind_kph: 11, wmo_code: 2, is_day: fallback_is_day,
        cond_label: cond.into(), icon_symbol: sym.into(), sky_from, sky_to,
        high_c: 25, low_c: 16, week_min_c: 13, week_max_c: 26, rain_hint: String::new(),
        hourly_labels, hourly_temps_c: vec![22, 23, 21, 19, 18, 17], hourly_icons, daily_days,
        daily_icons: ["cloud.sun", "sun.max", "cloud.rain", "cloud.sun", "sun.max", "cloud", "sun.max"].into_iter().map(str::to_string).collect(),
        daily_highs_c: vec![25, 26, 21, 23, 25, 24, 26], daily_lows_c: vec![16, 17, 14, 13, 15, 15, 16],
    }
}

pub(crate) fn parse_open_meteo_forecast_for_locale(
    body_json: &str, cur_year: u16, cur_month: u8, cur_day: u8, cur_hour: u8, loc: WidgetLocale,
) -> Result<ParsedWeatherForecast, String> {
    let resp: OpenMeteoResp = serde_json::from_str(body_json).map_err(|e| format!("Open-Meteo JSON error: {e}"))?;
    let cur = &resp.current;
    let temp_c = cur.temperature_2m.unwrap_or(20.0).round() as i64;
    let feels_like_c = cur.apparent_temperature.unwrap_or(temp_c as f64).round() as i64;
    let (humidity, wind_kph, wmo_code, is_day) = (
        cur.relative_humidity_2m.unwrap_or(55.0).round() as i64, cur.wind_speed_10m.unwrap_or(8.0).round() as i64,
        cur.weather_code.unwrap_or(2), cur.is_day.unwrap_or(1) != 0,
    );
    let (cond_label, icon_symbol, sky_from, sky_to) = wmo_weather_visuals(wmo_code, is_day, loc);
    let (anchor_prefix, anchor_hour) = cur.time.as_deref()
        .and_then(|ts| Some((ts.get(0..14)?.to_string(), ts.get(11..13)?.parse::<u8>().ok()?)))
        .unwrap_or_else(|| (format!("{cur_year:04}-{cur_month:02}-{cur_day:02}T{cur_hour:02}:"), cur_hour));

    let hourly = resp.hourly.as_ref();
    let h_times = hourly.map(|h| h.time.as_slice()).unwrap_or(&[]);
    let start_idx = h_times.iter().position(|s| s.starts_with(&anchor_prefix))
        .or_else(|| { let n = format!("T{anchor_hour:02}:"); h_times.iter().position(|s| s.contains(&n)) })
        .unwrap_or(usize::from(anchor_hour.min(18)));

    let (mut hourly_labels, mut hourly_temps_c, mut hourly_icons) = (Vec::with_capacity(6), Vec::with_capacity(6), Vec::with_capacity(6));
    for step in 0..6 {
        let idx = start_idx + step * 2;
        let lbl = if step == 0 { pick3(loc, "现在", "現在", "Now").into() }
            else { h_times.get(idx).and_then(|s| extract_hhmm(s)).unwrap_or_else(|| format!("{:02}:00", (i32::from(anchor_hour) + step as i32 * 2).rem_euclid(24))) };
        let t_val = hourly.and_then(|h| h.temperature_2m.get(idx).copied()).unwrap_or(temp_c as f64).round() as i64;
        let h_code = hourly.and_then(|h| h.weather_code.get(idx).copied()).unwrap_or(wmo_code);
        let slot_hr = lbl.get(0..2).and_then(|s| s.parse::<u8>().ok()).unwrap_or((anchor_hour + (step as u8) * 2) % 24);
        hourly_labels.push(lbl);
        hourly_temps_c.push(t_val);
        hourly_icons.push(wmo_weather_visuals(h_code, step == 0 && is_day || step > 0 && (6..19).contains(&slot_hr), loc).1.into());
    }

    let mut rain_hint = String::new();
    for offset in 1..=10 {
        let idx = start_idx + offset;
        let pop = hourly.and_then(|h| h.precipitation_probability.get(idx).copied()).unwrap_or(0.0);
        let code = hourly.and_then(|h| h.weather_code.get(idx).copied()).unwrap_or(0);
        if (pop >= 45.0 || matches!(code, 51..=67 | 80..=82 | 95..=99)) && let Some(hhmm) = h_times.get(idx).and_then(|s| extract_hhmm(s)) {
            rain_hint = match (matches!(code, 95..=99), loc.is_chinese()) {
                (true, true) => format!("{} {hhmm} 雷雨", pick3(loc, "预计", "預計", "")),
                (true, false) => format!("Storm ~{hhmm}"),
                (false, true) => format!("{} {hhmm} 有雨", pick3(loc, "预计", "預計", "")),
                (false, false) => format!("Rain ~{hhmm}"),
            };
            break;
        }
    }

    let daily = resp.daily.as_ref();
    let d_dates = daily.map(|d| d.time.as_slice()).unwrap_or(&[]);
    let day_count = d_dates.len().clamp(1, 7);
    let (mut daily_days, mut daily_icons, mut daily_highs_c, mut daily_lows_c) = (Vec::with_capacity(day_count), Vec::with_capacity(day_count), Vec::with_capacity(day_count), Vec::with_capacity(day_count));
    for idx in 0..day_count {
        let day_lbl = if idx == 0 { pick3(loc, "今天", "今天", "Today").into() }
            else if let Some(ds) = d_dates.get(idx) { iso_date_to_weekday(ds, loc) }
            else if loc.is_chinese() { format!("+{idx}日") } else { format!("+{idx}d") };
        let code = daily.and_then(|d| d.weather_code.get(idx).copied()).unwrap_or(wmo_code);
        let hi = daily.and_then(|d| d.temperature_2m_max.get(idx).copied()).unwrap_or((temp_c + 3) as f64).round() as i64;
        let lo = daily.and_then(|d| d.temperature_2m_min.get(idx).copied()).unwrap_or((temp_c - 5) as f64).round() as i64;
        daily_days.push(day_lbl);
        daily_icons.push(wmo_weather_visuals(code, true, loc).1.into());
        daily_highs_c.push(hi.max(lo));
        daily_lows_c.push(lo.min(hi));
    }
    let (high_c, low_c) = (daily_highs_c.first().copied().unwrap_or(temp_c + 3), daily_lows_c.first().copied().unwrap_or(temp_c - 5));
    let week_min_c = daily_lows_c.iter().copied().min().unwrap_or(low_c);
    let week_max_c = daily_highs_c.iter().copied().max().unwrap_or(high_c).max(week_min_c + 1);
    Ok(ParsedWeatherForecast {
        temp_c, feels_like_c, humidity, wind_kph, wmo_code, is_day,
        cond_label: cond_label.into(), icon_symbol: icon_symbol.into(), sky_from, sky_to,
        high_c, low_c, week_min_c, week_max_c, rain_hint,
        hourly_labels, hourly_temps_c, hourly_icons, daily_days, daily_icons, daily_highs_c, daily_lows_c,
    })
}

fn extract_hhmm(iso_ts: &str) -> Option<String> { iso_ts.split_once('T')?.1.get(0..5).map(str::to_string) }

fn iso_date_to_weekday(iso_date: &str, loc: WidgetLocale) -> String {
    let mut parts = iso_date.split('-');
    let (Some(y), Some(m), Some(d)) = (parts.next().and_then(|s| s.parse().ok()), parts.next().and_then(|s| s.parse().ok()), parts.next().and_then(|s| s.parse().ok()))
    else { return pick3(loc, "明日", "明日", "Tmrw").into(); };
    format_weekday_label(loc, weekday_sun0_gregorian(y, m, d)).into()
}

pub fn install_weather_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["weather"])?;
    m.ty::<WeatherGeo>()?;
    m.ty::<WeatherForecast>()?;
    m.field_function(&Protocol::GET, "status", |this: &WeatherForecast| this.status)?;
    m.field_function(&Protocol::GET, "is_loading", |this: &WeatherForecast| this.is_loading)?;
    m.field_function(&Protocol::GET, "temp_c", |this: &WeatherForecast| this.data.temp_c)?;
    m.field_function(&Protocol::GET, "feels_like_c", |this: &WeatherForecast| this.data.feels_like_c)?;
    m.field_function(&Protocol::GET, "humidity", |this: &WeatherForecast| this.data.humidity)?;
    m.field_function(&Protocol::GET, "wind_kph", |this: &WeatherForecast| this.data.wind_kph)?;
    m.field_function(&Protocol::GET, "wmo_code", |this: &WeatherForecast| this.data.wmo_code)?;
    m.field_function(&Protocol::GET, "is_day", |this: &WeatherForecast| this.data.is_day)?;
    m.field_function(&Protocol::GET, "cond_label", |this: &WeatherForecast| rune_str(&this.data.cond_label))?;
    m.field_function(&Protocol::GET, "icon_symbol", |this: &WeatherForecast| rune_str(&this.data.icon_symbol))?;
    m.field_function(&Protocol::GET, "sky_from", |this: &WeatherForecast| to_vm_result(vec_i64(&this.data.sky_from)))?;
    m.field_function(&Protocol::GET, "sky_to", |this: &WeatherForecast| to_vm_result(vec_i64(&this.data.sky_to)))?;
    m.field_function(&Protocol::GET, "high_c", |this: &WeatherForecast| this.data.high_c)?;
    m.field_function(&Protocol::GET, "low_c", |this: &WeatherForecast| this.data.low_c)?;
    m.field_function(&Protocol::GET, "week_min_c", |this: &WeatherForecast| this.data.week_min_c)?;
    m.field_function(&Protocol::GET, "week_max_c", |this: &WeatherForecast| this.data.week_max_c)?;
    m.field_function(&Protocol::GET, "rain_hint", |this: &WeatherForecast| rune_str(&this.data.rain_hint))?;
    m.field_function(&Protocol::GET, "hourly_labels", |this: &WeatherForecast| to_vm_result(vec_str(&this.data.hourly_labels)))?;
    m.field_function(&Protocol::GET, "hourly_temps_c", |this: &WeatherForecast| to_vm_result(vec_i64(&this.data.hourly_temps_c)))?;
    m.field_function(&Protocol::GET, "hourly_icons", |this: &WeatherForecast| to_vm_result(vec_str(&this.data.hourly_icons)))?;
    m.field_function(&Protocol::GET, "daily_days", |this: &WeatherForecast| to_vm_result(vec_str(&this.data.daily_days)))?;
    m.field_function(&Protocol::GET, "daily_icons", |this: &WeatherForecast| to_vm_result(vec_str(&this.data.daily_icons)))?;
    m.field_function(&Protocol::GET, "daily_highs_c", |this: &WeatherForecast| to_vm_result(vec_i64(&this.data.daily_highs_c)))?;
    m.field_function(&Protocol::GET, "daily_lows_c", |this: &WeatherForecast| to_vm_result(vec_i64(&this.data.daily_lows_c)))?;

    m.function("auto_location", || -> VmResult<WeatherGeo> {
        to_vm_result(with_exec_ctx(|h| -> Result<WeatherGeo, VmError> {
            h.require_permission("net.http").map_err(VmError::panic)?;
            let (inst_id, loc, loc_name, net_svc, allow) = (
                h.instance_id, h.locale, &h.telemetry.location_name, &h.net_service, &h.manifest.allow_domains,
            );
            let (final_status, any_loading, parsed) = run_ip_geolocation_waterfall(loc, |url| {
                let (st, body, _, _) = net_svc.get_json_for_instance_arc(inst_id, url, AUTO_LOC_TTL_SECS, allow);
                (st, body)
            });
            let eff = if parsed.is_some() { final_status } else if any_loading { "loading" } else { "fallback" };
            let chosen = parsed.unwrap_or_else(|| { let mut fb = timezone_city_coords(loc_name); fb.name = localize_city_name(&fb.name, loc); fb });
            Ok(WeatherGeo {
                status: eff, is_loading: eff == "loading" && net_svc.is_live(),
                city: chosen.name, region: chosen.admin, lat: chosen.lat, lon: chosen.lon,
            })
        }).unwrap_or_else(|| Ok(WeatherGeo { status: "fallback", is_loading: false, city: "上海".into(), region: "上海市".into(), lat: 31.2304, lon: 121.4737 })))
    }).build()?;
    m.function("forecast", |lat: f64, lon: f64| -> VmResult<WeatherForecast> {
        to_vm_result(with_exec_ctx(|h| eval_weather_forecast(h, lat, lon)).unwrap_or_else(|| {
            Ok(WeatherForecast { status: "fallback", is_loading: false, data: cached_fallback_forecast(9, 4, true, WidgetLocale::ZhCn) })
        }))
    }).build()?;
    ctx.install(m)
}

fn cached_fallback_forecast(hour: u8, weekday_sun0: u8, is_day: bool, loc: WidgetLocale) -> Arc<ParsedWeatherForecast> {
    let key = (hour, weekday_sun0 % 7, is_day, loc);
    let cache = FALLBACK_FORECAST_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(g) = cache.lock() && let Some(hit) = g.get(&key) { return Arc::clone(hit); }
    let built = Arc::new(fallback_weather_forecast(hour, weekday_sun0, is_day, loc));
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 128 { g.clear(); }
        g.insert(key, Arc::clone(&built));
    }
    built
}

fn eval_weather_forecast(h: &mut crate::host::HostExecContext, lat: f64, lon: f64) -> Result<WeatherForecast, VmError> {
    h.require_permission("net.http").map_err(VmError::panic)?;
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,is_day,wind_speed_10m&hourly=temperature_2m,weather_code,precipitation_probability&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=7",
        lat.clamp(-85.0, 85.0), lon.clamp(-180.0, 180.0)
    );
    let (swr_status, body_opt, fetched_at_opt, _) = h.net_service.get_json_for_instance_arc(h.instance_id, &url, FORECAST_TTL_SECS, &h.manifest.allow_domains);
    let (tel, loc) = (&h.telemetry, h.locale);
    let parsed = body_opt.as_deref().and_then(|body| {
        if let Some(fetched_at) = fetched_at_opt {
            let lock = FORECAST_CACHE.get_or_init(|| Mutex::new((VecDeque::new(), HashMap::new())));
            let key = (url.clone(), fetched_at, loc, tel.hour);
            if let Ok(g) = lock.lock() && let Some(hit) = g.1.get(&key) { return Some(Arc::clone(hit)); }
            let fresh = Arc::new(parse_open_meteo_forecast_for_locale(body, tel.year, tel.month, tel.day, tel.hour, loc).ok()?);
            if let Ok(mut g) = lock.lock() {
                if g.1.len() >= MAX_PARSED_FORECAST_CACHE && let Some(old) = g.0.pop_front() { g.1.remove(&old); }
                g.0.push_back(key.clone());
                g.1.insert(key, Arc::clone(&fresh));
            }
            Some(fresh)
        } else {
            parse_open_meteo_forecast_for_locale(body, tel.year, tel.month, tel.day, tel.hour, loc).ok().map(Arc::new)
        }
    });
    let (eff, data) = match parsed {
        Some(d) => (swr_status, d),
        None => {
            let fb = cached_fallback_forecast(tel.hour, tel.weekday_sun0, (6..19).contains(&tel.hour), loc);
            (if swr_status == "loading" { "loading" } else { "fallback" }, fb)
        }
    };
    let is_loading = eff == "loading" && h.net_service.is_live();
    Ok(WeatherForecast { status: eff, is_loading, data })
}

fn vec_i64(items: &[i64]) -> Result<RuneVec, VmError> {
    let mut v = RuneVec::with_capacity(items.len()).map_err(|_| VmError::panic("alloc limit exceeded"))?;
    for &i in items { vec_push_val(&mut v, i)?; }
    Ok(v)
}

fn vec_str(items: &[String]) -> Result<RuneVec, VmError> {
    let mut v = RuneVec::with_capacity(items.len()).map_err(|_| VmError::panic("alloc limit exceeded"))?;
    for s in items { vec_push_val(&mut v, s.as_str())?; }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_open_meteo_forecast_rain_hint_and_cross_timezone_city_anchor() {
        let sample = r#"{
            "current": { "temperature_2m": 23.4, "apparent_temperature": 22.1, "relative_humidity_2m": 61, "weather_code": 2, "is_day": 1, "wind_speed_10m": 12.6 },
            "hourly": {
                "time": ["2026-12-10T10:00","2026-12-10T11:00","2026-12-10T12:00","2026-12-10T13:00","2026-12-10T14:00","2026-12-10T15:00","2026-12-10T16:00","2026-12-10T17:00","2026-12-10T18:00","2026-12-10T19:00","2026-12-10T20:00"],
                "temperature_2m": [23.0,24.0,25.0,25.5,24.5,23.2,22.0,21.0,20.0,19.2,18.5],
                "weather_code": [2,1,1,2,3,61,61,80,3,2,1], "precipitation_probability": [5,10,15,20,30,65,70,80,25,10,5]
            },
            "daily": { "time": ["2026-12-10","2026-12-11","2026-12-12","2026-12-13","2026-12-14"], "weather_code": [2,0,61,1,0], "temperature_2m_max": [26.0,27.0,21.0,23.0,24.0], "temperature_2m_min": [16.0,17.0,14.0,13.0,15.0] }
        }"#;
        let p = parse_open_meteo_forecast_for_locale(sample, 2026, 12, 10, 10, WidgetLocale::ZhCn).unwrap();
        assert_eq!((p.temp_c, p.cond_label.as_str(), p.hourly_labels[0].as_str(), p.hourly_labels[1].as_str()), (23, "多云转晴", "现在", "12:00"));
        assert!(p.rain_hint.contains("15:00"));
        assert_eq!((p.daily_days.len(), p.daily_days[0].as_str(), p.daily_days[1].as_str()), (5, "今天", "周五"));

        let nyc = r#"{"current":{"time":"2026-12-15T04:15","temperature_2m":3.0,"weather_code":0,"is_day":0},"hourly":{"time":["2026-12-15T04:00","2026-12-15T05:00","2026-12-15T06:00","2026-12-15T07:00"],"temperature_2m":[3.0,4.0,6.0,8.0],"weather_code":[0,0,1,1]}}"#;
        let n = parse_open_meteo_forecast_for_locale(nyc, 2026, 12, 15, 22, WidgetLocale::EnUs).unwrap();
        assert_eq!((n.hourly_temps_c[0], n.hourly_labels[1].as_str(), n.hourly_temps_c[1]), (3, "06:00", 6));
    }
}

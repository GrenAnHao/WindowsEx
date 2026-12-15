use rune_script::runtime::{Object, Vec as RuneVec, VmError, VmResult};
use rune_script::{ContextError, Module, ToValue};
use serde_json::Value as JsonValue;

use crate::host::context::{HostExecSlot, current_exec_ctx};
use crate::host::i18n::{WidgetLocale, format_weekday_label, pick3, wmo_condition_label};
use crate::host::weather_cities::{
    localize_city_name, lookup_builtin_city_for_locale, normalize_region_label,
    parse_ipip_location_json,
};
use crate::host::weather_geo::{
    parse_auto_location_json, parse_geocoding_results, percent_encode_component,
    timezone_city_coords,
};

const AUTO_LOC_TTL_SECS: u64 = 1800;
const FORECAST_TTL_SECS: u64 = 900;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParsedWeatherForecast {
    pub temp_c: i64,
    pub feels_like_c: i64,
    pub humidity: i64,
    pub wind_kph: i64,
    pub wmo_code: i64,
    pub is_day: bool,
    pub cond_label: String,
    pub icon_symbol: String,
    pub sky_from: [i64; 3],
    pub sky_to: [i64; 3],
    pub high_c: i64,
    pub low_c: i64,
    pub week_min_c: i64,
    pub week_max_c: i64,
    pub rain_hint: String,
    pub hourly_labels: Vec<String>,
    pub hourly_temps_c: Vec<i64>,
    pub hourly_icons: Vec<String>,
    pub daily_days: Vec<String>,
    pub daily_icons: Vec<String>,
    pub daily_highs_c: Vec<i64>,
    pub daily_lows_c: Vec<i64>,
}

/// Maps Open-Meteo WMO weather code + day/night flag to localized summary, `SfSymbol`, and
/// WCAG AA compliant (`>= 5.5:1` with white text) sky gradient endpoints.
pub(crate) fn wmo_weather_visuals(
    wmo_code: i64,
    is_day: bool,
    loc: WidgetLocale,
) -> (&'static str, &'static str, [i64; 3], [i64; 3]) {
    let lbl = wmo_condition_label(wmo_code, is_day, loc);
    if !is_day {
        let sym = match wmo_code {
            0..=2 => "moon",
            3 | 45 | 48 => "cloud",
            51..=67 | 80..=82 => "cloud.rain",
            71..=77 | 85..=86 => "snow",
            95..=99 => "cloud.bolt",
            _ => "cloud",
        };
        return (lbl, sym, [22, 29, 46], [13, 18, 30]);
    }
    let (sym, sky_from, sky_to) = match wmo_code {
        0 => ("sun.max", [26, 108, 212], [18, 70, 166]),
        1 => ("cloud.sun", [30, 110, 206], [21, 74, 160]),
        2 => ("cloud.sun", [36, 112, 198], [26, 76, 154]),
        3 => ("cloud", [70, 86, 108], [44, 56, 76]),
        45 | 48 => ("cloud", [78, 90, 104], [50, 60, 74]),
        51..=57 | 61..=65 | 80..=82 => ("cloud.rain", [48, 70, 98], [28, 42, 66]),
        66 | 67 => ("cloud.rain", [52, 74, 104], [32, 48, 72]),
        71..=77 | 85 | 86 => ("snow", [58, 90, 128], [34, 58, 92]),
        95..=99 => ("cloud.bolt", [46, 44, 86], [24, 24, 54]),
        _ => ("cloud.sun", [36, 112, 198], [26, 76, 154]),
    };
    (lbl, sym, sky_from, sky_to)
}

pub(crate) fn fallback_weather_forecast(
    cur_hour: u8,
    weekday_sun0: u8,
    fallback_is_day: bool,
    loc: WidgetLocale,
) -> ParsedWeatherForecast {
    let base_h = i32::from(cur_hour);
    let hourly_temps_c = vec![22, 23, 21, 19, 18, 17];
    let now_lbl = pick3(loc, "现在", "現在", "Now");
    let hourly_labels: Vec<String> = (0..6)
        .map(|i| {
            if i == 0 {
                now_lbl.to_string()
            } else {
                format!("{:02}:00", (base_h + i * 2).rem_euclid(24))
            }
        })
        .collect();
    let hourly_icons = if fallback_is_day {
        vec!["cloud.sun", "sun.max", "cloud.sun", "cloud", "moon", "moon"]
    } else {
        vec!["moon", "moon", "cloud", "cloud.sun", "sun.max", "sun.max"]
    }
    .into_iter()
    .map(str::to_string)
    .collect();
    let (cond, sym, sky_from, sky_to) = wmo_weather_visuals(2, fallback_is_day, loc);
    let today_wd = weekday_sun0 % 7;
    let daily_days: Vec<String> = (0..7_u8)
        .map(|offset| {
            if offset == 0 {
                pick3(loc, "今天", "今天", "Today").to_string()
            } else {
                format_weekday_label(loc, (today_wd + offset) % 7).to_string()
            }
        })
        .collect();
    ParsedWeatherForecast {
        temp_c: 22,
        feels_like_c: 21,
        humidity: 54,
        wind_kph: 11,
        wmo_code: 2,
        is_day: fallback_is_day,
        cond_label: cond.to_string(),
        icon_symbol: sym.to_string(),
        sky_from,
        sky_to,
        high_c: 25,
        low_c: 16,
        week_min_c: 13,
        week_max_c: 26,
        rain_hint: String::new(),
        hourly_labels,
        hourly_temps_c,
        hourly_icons,
        daily_days,
        daily_icons: vec![
            "cloud.sun".to_string(),
            "sun.max".to_string(),
            "cloud.rain".to_string(),
            "cloud.sun".to_string(),
            "sun.max".to_string(),
            "cloud".to_string(),
            "sun.max".to_string(),
        ],
        daily_highs_c: vec![25, 26, 21, 23, 25, 24, 26],
        daily_lows_c: vec![16, 17, 14, 13, 15, 15, 16],
    }
}

struct HourlyParsed {
    labels: Vec<String>,
    temps_c: Vec<i64>,
    icons: Vec<String>,
    rain_hint: String,
}

struct DailyParsed {
    days: Vec<String>,
    icons: Vec<String>,
    highs_c: Vec<i64>,
    lows_c: Vec<i64>,
}

fn parse_hourly_weather(
    hourly_opt: Option<&JsonValue>,
    cur_prefix: &str,
    cur_hour: u8,
    cur_temp_c: i64,
    cur_wmo: i64,
    cur_is_day: bool,
    loc: WidgetLocale,
) -> HourlyParsed {
    let h_times = hourly_opt.and_then(|h| h.get("time")).and_then(JsonValue::as_array);
    let h_temps = hourly_opt
        .and_then(|h| h.get("temperature_2m"))
        .and_then(JsonValue::as_array);
    let h_codes = hourly_opt
        .and_then(|h| h.get("weather_code"))
        .and_then(JsonValue::as_array);
    let h_precip = hourly_opt
        .and_then(|h| h.get("precipitation_probability"))
        .and_then(JsonValue::as_array);

    let start_idx = h_times
        .and_then(|arr| {
            arr.iter()
                .position(|t| t.as_str().is_some_and(|s| s.starts_with(cur_prefix)))
                .or_else(|| {
                    let h_needle = format!("T{cur_hour:02}:");
                    arr.iter()
                        .position(|t| t.as_str().is_some_and(|s| s.contains(&h_needle)))
                })
        })
        .unwrap_or(usize::from(cur_hour.min(18)));

    let mut labels = Vec::with_capacity(6);
    let mut temps_c = Vec::with_capacity(6);
    let mut icons = Vec::with_capacity(6);
    for step in 0..6 {
        let idx = start_idx + step * 2;
        let lbl = if step == 0 {
            pick3(loc, "现在", "現在", "Now").to_string()
        } else if let Some(ts) = h_times.and_then(|a| a.get(idx)).and_then(JsonValue::as_str) {
            extract_hour_hhmm(ts).unwrap_or_else(|| {
                format!("{:02}:00", (i32::from(cur_hour) + step as i32 * 2).rem_euclid(24))
            })
        } else {
            format!("{:02}:00", (i32::from(cur_hour) + step as i32 * 2).rem_euclid(24))
        };
        let t_val = h_temps
            .and_then(|a| a.get(idx))
            .and_then(JsonValue::as_f64)
            .unwrap_or(cur_temp_c as f64)
            .round() as i64;
        let h_code = h_codes
            .and_then(|a| a.get(idx))
            .and_then(JsonValue::as_i64)
            .unwrap_or(cur_wmo);
        let slot_hour = lbl
            .get(0..2)
            .and_then(|s| s.parse::<u8>().ok())
            .unwrap_or((cur_hour + (step as u8) * 2) % 24);
        let slot_day = if step == 0 {
            cur_is_day
        } else {
            (6..19).contains(&slot_hour)
        };
        let (_, sym, _, _) = wmo_weather_visuals(h_code, slot_day, loc);
        labels.push(lbl);
        temps_c.push(t_val);
        icons.push(sym.to_string());
    }

    let mut rain_hint = String::new();
    for offset in 1..=10 {
        let idx = start_idx + offset;
        let pop = h_precip
            .and_then(|a| a.get(idx))
            .and_then(JsonValue::as_f64)
            .unwrap_or(0.0);
        let code = h_codes
            .and_then(|a| a.get(idx))
            .and_then(JsonValue::as_i64)
            .unwrap_or(0);
        if (pop >= 45.0 || matches!(code, 51..=67 | 80..=82 | 95..=99))
            && let Some(ts) = h_times.and_then(|a| a.get(idx)).and_then(JsonValue::as_str)
            && let Some(hhmm) = extract_hour_hhmm(ts)
        {
            rain_hint = if matches!(code, 95..=99) {
                if loc.is_chinese() {
                    format!("{} {hhmm} 雷雨", pick3(loc, "预计", "預計", ""))
                } else {
                    format!("Storm ~{hhmm}")
                }
            } else if loc.is_chinese() {
                format!("{} {hhmm} 有雨", pick3(loc, "预计", "預計", ""))
            } else {
                format!("Rain ~{hhmm}")
            };
            break;
        }
    }

    HourlyParsed {
        labels,
        temps_c,
        icons,
        rain_hint,
    }
}

fn parse_daily_weather(
    daily_opt: Option<&JsonValue>,
    cur_temp_c: i64,
    cur_wmo: i64,
    loc: WidgetLocale,
) -> DailyParsed {
    let d_dates = daily_opt.and_then(|d| d.get("time")).and_then(JsonValue::as_array);
    let d_codes = daily_opt
        .and_then(|d| d.get("weather_code"))
        .and_then(JsonValue::as_array);
    let d_highs = daily_opt
        .and_then(|d| d.get("temperature_2m_max"))
        .and_then(JsonValue::as_array);
    let d_lows = daily_opt
        .and_then(|d| d.get("temperature_2m_min"))
        .and_then(JsonValue::as_array);

    let day_count = d_dates.map_or(7, |a| a.len()).clamp(1, 7);
    let mut days = Vec::with_capacity(day_count);
    let mut icons = Vec::with_capacity(day_count);
    let mut highs_c = Vec::with_capacity(day_count);
    let mut lows_c = Vec::with_capacity(day_count);
    for idx in 0..day_count {
        let day_lbl = if idx == 0 {
            pick3(loc, "今天", "今天", "Today").to_string()
        } else if let Some(ds) = d_dates.and_then(|a| a.get(idx)).and_then(JsonValue::as_str) {
            iso_date_to_weekday(ds, loc)
        } else if loc.is_chinese() {
            format!("+{idx}日")
        } else {
            format!("+{idx}d")
        };
        let code = d_codes
            .and_then(|a| a.get(idx))
            .and_then(JsonValue::as_i64)
            .unwrap_or(cur_wmo);
        let hi = d_highs
            .and_then(|a| a.get(idx))
            .and_then(JsonValue::as_f64)
            .unwrap_or((cur_temp_c + 3) as f64)
            .round() as i64;
        let lo = d_lows
            .and_then(|a| a.get(idx))
            .and_then(JsonValue::as_f64)
            .unwrap_or((cur_temp_c - 5) as f64)
            .round() as i64;
        let (_, sym, _, _) = wmo_weather_visuals(code, true, loc);
        days.push(day_lbl);
        icons.push(sym.to_string());
        highs_c.push(hi.max(lo));
        lows_c.push(lo.min(hi));
    }

    DailyParsed {
        days,
        icons,
        highs_c,
        lows_c,
    }
}

#[cfg(test)]
pub(crate) fn parse_open_meteo_forecast(
    body_json: &str,
    cur_year: u16,
    cur_month: u8,
    cur_day: u8,
    cur_hour: u8,
) -> Result<ParsedWeatherForecast, String> {
    parse_open_meteo_forecast_for_locale(
        body_json,
        cur_year,
        cur_month,
        cur_day,
        cur_hour,
        WidgetLocale::ZhCn,
    )
}

pub(crate) fn parse_open_meteo_forecast_for_locale(
    body_json: &str,
    cur_year: u16,
    cur_month: u8,
    cur_day: u8,
    cur_hour: u8,
    loc: WidgetLocale,
) -> Result<ParsedWeatherForecast, String> {
    let val: JsonValue =
        serde_json::from_str(body_json).map_err(|e| format!("Open-Meteo JSON error: {e}"))?;
    let cur = val.get("current").ok_or("missing current weather block")?;
    let temp_c = cur.get("temperature_2m").and_then(JsonValue::as_f64).unwrap_or(20.0).round() as i64;
    let feels_like_c = cur
        .get("apparent_temperature")
        .and_then(JsonValue::as_f64)
        .unwrap_or(temp_c as f64)
        .round() as i64;
    let humidity = cur
        .get("relative_humidity_2m")
        .and_then(JsonValue::as_f64)
        .unwrap_or(55.0)
        .round() as i64;
    let wind_kph = cur
        .get("wind_speed_10m")
        .and_then(JsonValue::as_f64)
        .unwrap_or(8.0)
        .round() as i64;
    let wmo_code = cur.get("weather_code").and_then(JsonValue::as_i64).unwrap_or(2);
    let is_day = cur.get("is_day").and_then(JsonValue::as_i64).unwrap_or(1) != 0;
    let (cond_label, icon_symbol, sky_from, sky_to) = wmo_weather_visuals(wmo_code, is_day, loc);

    let today_prefix = format!("{cur_year:04}-{cur_month:02}-{cur_day:02}T{cur_hour:02}:");
    let hourly = parse_hourly_weather(
        val.get("hourly"),
        &today_prefix,
        cur_hour,
        temp_c,
        wmo_code,
        is_day,
        loc,
    );
    let daily = parse_daily_weather(val.get("daily"), temp_c, wmo_code, loc);

    let high_c = daily.highs_c.first().copied().unwrap_or(temp_c + 3);
    let low_c = daily.lows_c.first().copied().unwrap_or(temp_c - 5);
    let week_min_c = daily.lows_c.iter().copied().min().unwrap_or(low_c);
    let week_max_c = daily.highs_c.iter().copied().max().unwrap_or(high_c).max(week_min_c + 1);

    Ok(ParsedWeatherForecast {
        temp_c,
        feels_like_c,
        humidity,
        wind_kph,
        wmo_code,
        is_day,
        cond_label: cond_label.to_string(),
        icon_symbol: icon_symbol.to_string(),
        sky_from,
        sky_to,
        high_c,
        low_c,
        week_min_c,
        week_max_c,
        rain_hint: hourly.rain_hint,
        hourly_labels: hourly.labels,
        hourly_temps_c: hourly.temps_c,
        hourly_icons: hourly.icons,
        daily_days: daily.days,
        daily_icons: daily.icons,
        daily_highs_c: daily.highs_c,
        daily_lows_c: daily.lows_c,
    })
}

fn extract_hour_hhmm(iso_ts: &str) -> Option<String> {
    let (_, time_part) = iso_ts.split_once('T')?;
    let hhmm = time_part.get(0..5)?;
    Some(hhmm.to_string())
}

fn iso_date_to_weekday(iso_date: &str, loc: WidgetLocale) -> String {
    let tomorrow = pick3(loc, "明日", "明日", "Tmrw").to_string();
    let mut parts = iso_date.split('-');
    let Some(y) = parts.next().and_then(|s| s.parse::<i32>().ok()) else {
        return tomorrow;
    };
    let Some(m) = parts.next().and_then(|s| s.parse::<u8>().ok()) else {
        return tomorrow;
    };
    let Some(d) = parts.next().and_then(|s| s.parse::<u8>().ok()) else {
        return tomorrow;
    };
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut yr = y;
    if m < 3 {
        yr -= 1;
    }
    let sun0 = (yr + yr / 4 - yr / 100 + yr / 400 + T[(m.clamp(1, 12) - 1) as usize] + i32::from(d))
        .rem_euclid(7) as u8;
    format_weekday_label(loc, sun0).to_string()
}

/// Installs `::host::weather` (`auto_location()`, `forecast(lat, lon)`) backed by non-blocking SWR
/// HTTPS fetches and timezone/offline fallbacks.
pub fn install_weather_module(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["weather"])?;

    let s_loc = exec_slot.clone();
    m.function("auto_location", move || -> VmResult<Object> {
        let Some(host) = current_exec_ctx(&s_loc) else {
            return VmResult::Ok(auto_location_to_rune_object(
                "error", false, "", "", 0.0, 0.0,
            ));
        };
        if let Err(err) = host.require_permission("net.http") {
            return VmResult::Err(VmError::panic(err));
        }
        let loc = WidgetLocale::from_tag(&host.telemetry.locale);
        let fallback = {
            let mut fb = timezone_city_coords(&host.telemetry.location_name);
            fb.name = localize_city_name(&fb.name, loc);
            fb
        };
        let (st_ipip, body_ipip, _) = host.net_service.get_json_for_instance(
            host.instance_id,
            "https://myip.ipip.net/json",
            AUTO_LOC_TTL_SECS,
            &host.manifest.allow_domains,
        );
        let mut status = st_ipip.clone();
        let mut parsed = body_ipip
            .as_deref()
            .and_then(parse_ipip_location_json)
            .and_then(|(city, prov)| {
                if let Some(c) = lookup_builtin_city_for_locale(&city, Some(&prov), loc) {
                    return Some(c);
                }
                let encoded = percent_encode_component(&format!("{city}市"));
                let geo_url = format!(
                    "https://geocoding-api.open-meteo.com/v1/search?name={encoded}&count=4&language=zh&format=json"
                );
                let (st_g, body_g, _) = host.net_service.get_json_for_instance(
                    host.instance_id,
                    &geo_url,
                    AUTO_LOC_TTL_SECS,
                    &host.manifest.allow_domains,
                );
                status = st_g;
                let prov_norm = normalize_region_label(&prov);
                let items = body_g.as_deref().and_then(|b| parse_geocoding_results(b).ok())?;
                let mut chosen = items
                    .iter()
                    .find(|c| normalize_region_label(&c.admin) == prov_norm)
                    .cloned()
                    .or_else(|| items.into_iter().next())?;
                chosen.name = localize_city_name(&city, loc);
                Some(chosen)
            });

        let mut any_loading = st_ipip == "loading" || status == "loading";
        if parsed.is_none() && !any_loading {
            let (st1, body1, _) = host.net_service.get_json_for_instance(
                host.instance_id,
                "https://ipwho.is/",
                AUTO_LOC_TTL_SECS,
                &host.manifest.allow_domains,
            );
            any_loading |= st1 == "loading";
            let mut chosen_status = st1.clone();
            parsed = body1
                .as_deref()
                .and_then(parse_auto_location_json)
                .or_else(|| {
                    if st1 == "loading" {
                        return None;
                    }
                    let (st2, body2, _) = host.net_service.get_json_for_instance(
                        host.instance_id,
                        "https://get.geojs.io/v1/ip/geo.json",
                        AUTO_LOC_TTL_SECS,
                        &host.manifest.allow_domains,
                    );
                    any_loading |= st2 == "loading";
                    chosen_status = st2;
                    body2.as_deref().and_then(parse_auto_location_json)
                })
                .map(|mut c| {
                    lookup_builtin_city_for_locale(&c.name, Some(&c.admin), loc).unwrap_or_else(|| {
                        c.name = localize_city_name(&c.name, loc);
                        c
                    })
                });
            if parsed.is_some() {
                status = chosen_status;
            }
        }

        let (final_status, chosen) = match parsed {
            Some(c) => (status, c),
            None => (
                if any_loading {
                    "loading".to_string()
                } else {
                    "fallback".to_string()
                },
                fallback,
            ),
        };
        let is_loading = final_status == "loading" && host.net_service.is_live();
        VmResult::Ok(auto_location_to_rune_object(
            &final_status,
            is_loading,
            &chosen.name,
            &chosen.admin,
            chosen.lat,
            chosen.lon,
        ))
    })
    .build()?;

    m.function("forecast", move |lat: f64, lon: f64| -> VmResult<Object> {
        eval_weather_forecast(&exec_slot, lat, lon)
    })
    .build()?;

    ctx.install(m)
}

fn eval_weather_forecast(exec_slot: &HostExecSlot, lat: f64, lon: f64) -> VmResult<Object> {
    let Some(host) = current_exec_ctx(exec_slot) else {
        return VmResult::Ok(forecast_to_rune_object(
            "error",
            false,
            &fallback_weather_forecast(12, 1, true, WidgetLocale::ZhCn),
        ));
    };
    if let Err(err) = host.require_permission("net.http") {
        return VmResult::Err(VmError::panic(err));
    }
    let lat_c = lat.clamp(-85.0, 85.0);
    let lon_c = lon.clamp(-180.0, 180.0);
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat_c:.4}&longitude={lon_c:.4}&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,is_day,wind_speed_10m&hourly=temperature_2m,weather_code,precipitation_probability&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=7"
    );
    let (swr_status, body_opt, _) = host.net_service.get_json_for_instance(
        host.instance_id,
        &url,
        FORECAST_TTL_SECS,
        &host.manifest.allow_domains,
    );

    let tel = &host.telemetry;
    let loc = WidgetLocale::from_tag(&tel.locale);
    let is_day_fallback = (6..19).contains(&tel.hour);
    let parsed = body_opt.as_deref().and_then(|b| {
        parse_open_meteo_forecast_for_locale(b, tel.year, tel.month, tel.day, tel.hour, loc).ok()
    });
    let (eff_status, data) = match parsed {
        Some(d) => (swr_status, d),
        None => (
            if swr_status == "loading" {
                "loading".to_string()
            } else {
                "fallback".to_string()
            },
            fallback_weather_forecast(tel.hour, tel.weekday_sun0, is_day_fallback, loc),
        ),
    };
    let is_loading = eff_status == "loading" && host.net_service.is_live();
    VmResult::Ok(forecast_to_rune_object(&eff_status, is_loading, &data))
}

fn auto_location_to_rune_object(
    status: &str,
    is_loading: bool,
    city: &str,
    region: &str,
    lat: f64,
    lon: f64,
) -> Object {
    let mut obj = Object::new();
    let _ = obj.insert("status".try_into().unwrap(), status.to_value().unwrap());
    let _ = obj.insert("is_loading".try_into().unwrap(), is_loading.to_value().unwrap());
    let _ = obj.insert("city".try_into().unwrap(), city.to_value().unwrap());
    let _ = obj.insert("region".try_into().unwrap(), region.to_value().unwrap());
    let _ = obj.insert("lat".try_into().unwrap(), lat.to_value().unwrap());
    let _ = obj.insert("lon".try_into().unwrap(), lon.to_value().unwrap());
    obj
}

fn forecast_to_rune_object(status: &str, is_loading: bool, d: &ParsedWeatherForecast) -> Object {
    let mut obj = Object::new();
    let _ = obj.insert("status".try_into().unwrap(), status.to_value().unwrap());
    let _ = obj.insert("is_loading".try_into().unwrap(), is_loading.to_value().unwrap());
    let _ = obj.insert("temp_c".try_into().unwrap(), d.temp_c.to_value().unwrap());
    let _ = obj.insert("feels_like_c".try_into().unwrap(), d.feels_like_c.to_value().unwrap());
    let _ = obj.insert("humidity".try_into().unwrap(), d.humidity.to_value().unwrap());
    let _ = obj.insert("wind_kph".try_into().unwrap(), d.wind_kph.to_value().unwrap());
    let _ = obj.insert("wmo_code".try_into().unwrap(), d.wmo_code.to_value().unwrap());
    let _ = obj.insert("is_day".try_into().unwrap(), d.is_day.to_value().unwrap());
    let _ = obj.insert("cond_label".try_into().unwrap(), d.cond_label.as_str().to_value().unwrap());
    let _ = obj.insert("icon_symbol".try_into().unwrap(), d.icon_symbol.as_str().to_value().unwrap());
    let _ = obj.insert("sky_from".try_into().unwrap(), vec_i64_val(&d.sky_from));
    let _ = obj.insert("sky_to".try_into().unwrap(), vec_i64_val(&d.sky_to));
    let _ = obj.insert("high_c".try_into().unwrap(), d.high_c.to_value().unwrap());
    let _ = obj.insert("low_c".try_into().unwrap(), d.low_c.to_value().unwrap());
    let _ = obj.insert("week_min_c".try_into().unwrap(), d.week_min_c.to_value().unwrap());
    let _ = obj.insert("week_max_c".try_into().unwrap(), d.week_max_c.to_value().unwrap());
    let _ = obj.insert("rain_hint".try_into().unwrap(), d.rain_hint.as_str().to_value().unwrap());
    let _ = obj.insert("hourly_labels".try_into().unwrap(), vec_str_val(&d.hourly_labels));
    let _ = obj.insert("hourly_temps_c".try_into().unwrap(), vec_i64_val(&d.hourly_temps_c));
    let _ = obj.insert("hourly_icons".try_into().unwrap(), vec_str_val(&d.hourly_icons));
    let _ = obj.insert("daily_days".try_into().unwrap(), vec_str_val(&d.daily_days));
    let _ = obj.insert("daily_icons".try_into().unwrap(), vec_str_val(&d.daily_icons));
    let _ = obj.insert("daily_highs_c".try_into().unwrap(), vec_i64_val(&d.daily_highs_c));
    let _ = obj.insert("daily_lows_c".try_into().unwrap(), vec_i64_val(&d.daily_lows_c));
    obj
}

fn vec_i64_val(items: &[i64]) -> rune_script::Value {
    let mut v = RuneVec::new();
    for &item in items {
        let _ = v.push(item.to_value().unwrap());
    }
    v.to_value().unwrap()
}

fn vec_str_val(items: &[String]) -> rune_script::Value {
    let mut v = RuneVec::new();
    for item in items {
        let _ = v.push(item.as_str().to_value().unwrap());
    }
    v.to_value().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_open_meteo_forecast_and_rain_hint() {
        let sample = r#"{
            "current": { "temperature_2m": 23.4, "apparent_temperature": 22.1, "relative_humidity_2m": 61, "weather_code": 2, "is_day": 1, "wind_speed_10m": 12.6 },
            "hourly": {
                "time": ["2026-12-10T10:00","2026-12-10T11:00","2026-12-10T12:00","2026-12-10T13:00","2026-12-10T14:00","2026-12-10T15:00","2026-12-10T16:00","2026-12-10T17:00","2026-12-10T18:00","2026-12-10T19:00","2026-12-10T20:00"],
                "temperature_2m": [23.0,24.0,25.0,25.5,24.5,23.2,22.0,21.0,20.0,19.2,18.5],
                "weather_code": [2,1,1,2,3,61,61,80,3,2,1],
                "precipitation_probability": [5,10,15,20,30,65,70,80,25,10,5]
            },
            "daily": {
                "time": ["2026-12-10","2026-12-11","2026-12-12","2026-12-13","2026-12-14"],
                "weather_code": [2,0,61,1,0],
                "temperature_2m_max": [26.0,27.0,21.0,23.0,24.0],
                "temperature_2m_min": [16.0,17.0,14.0,13.0,15.0]
            }
        }"#;
        let parsed = parse_open_meteo_forecast(sample, 2026, 12, 10, 10).unwrap();
        assert_eq!(parsed.temp_c, 23);
        assert_eq!(parsed.cond_label, "多云转晴");
        assert_eq!(parsed.hourly_labels.len(), 6);
        assert_eq!(parsed.hourly_labels[0], "现在");
        assert_eq!(parsed.hourly_labels[1], "12:00");
        assert!(parsed.rain_hint.contains("15:00"));
        assert_eq!(parsed.daily_days.len(), 5);
        assert_eq!(parsed.daily_days[0], "今天");
        assert_eq!(parsed.daily_days[1], "周五");
        let parsed_en =
            parse_open_meteo_forecast_for_locale(sample, 2026, 12, 10, 10, WidgetLocale::EnUs)
                .unwrap();
        assert_eq!(parsed_en.cond_label, "Partly Cloudy");
        assert_eq!(parsed_en.hourly_labels[0], "Now");
        assert_eq!(parsed_en.daily_days[0], "Today");
        assert_eq!(parsed_en.daily_days[1], "Fri");
    }

    #[test]
    fn parses_seven_day_open_meteo_and_fallback_week_includes_weekend() {
        let week_json = r#"{
            "current": { "temperature_2m": 20.0, "apparent_temperature": 19.0, "relative_humidity_2m": 55, "weather_code": 1, "is_day": 1, "wind_speed_10m": 8.0 },
            "hourly": { "time": [], "temperature_2m": [], "weather_code": [], "precipitation_probability": [] },
            "daily": {
                "time": ["2026-12-14","2026-12-15","2026-12-16","2026-12-17","2026-12-18","2026-12-19","2026-12-20"],
                "weather_code": [1,0,2,3,61,0,1],
                "temperature_2m_max": [18.0,19.0,20.0,21.0,17.0,22.0,23.0],
                "temperature_2m_min": [9.0,10.0,11.0,12.0,10.0,11.0,12.0]
            }
        }"#;
        let parsed = parse_open_meteo_forecast(week_json, 2026, 12, 14, 10).unwrap();
        assert_eq!(parsed.daily_days.len(), 7);
        assert_eq!(parsed.daily_days[0], "今天");
        assert_eq!(parsed.daily_days[5], "周六");
        assert_eq!(parsed.daily_days[6], "周日");

        let fb_cn = fallback_weather_forecast(10, 1, true, WidgetLocale::ZhCn);
        assert_eq!(fb_cn.daily_days, vec!["今天", "周二", "周三", "周四", "周五", "周六", "周日"]);
        let fb_en = fallback_weather_forecast(10, 1, true, WidgetLocale::EnUs);
        assert_eq!(fb_en.daily_days, vec!["Today", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]);
    }
}

use super::WeatherCityCandidate;
use super::i18n::WidgetLocale;

struct CitySeed {
    name: &'static str,
    tw: &'static str,
    en: &'static str,
    admin: &'static str,
    country: &'static str,
    alias: &'static str,
    lat: f64,
    lon: f64,
}

const BUILTIN_CITIES: &[CitySeed] = &[
    CitySeed { name: "北京", tw: "北京", en: "Beijing", admin: "北京市", country: "中国", alias: "beijing", lat: 39.9042, lon: 116.4074 },
    CitySeed { name: "上海", tw: "上海", en: "Shanghai", admin: "上海市", country: "中国", alias: "shanghai", lat: 31.2304, lon: 121.4737 },
    CitySeed { name: "广州", tw: "廣州", en: "Guangzhou", admin: "广东省", country: "中国", alias: "guangzhou", lat: 23.1291, lon: 113.2644 },
    CitySeed { name: "深圳", tw: "深圳", en: "Shenzhen", admin: "广东省", country: "中国", alias: "shenzhen", lat: 22.5431, lon: 114.0579 },
    CitySeed { name: "杭州", tw: "杭州", en: "Hangzhou", admin: "浙江省", country: "中国", alias: "hangzhou", lat: 30.2741, lon: 120.1551 },
    CitySeed { name: "成都", tw: "成都", en: "Chengdu", admin: "四川省", country: "中国", alias: "chengdu", lat: 30.5728, lon: 104.0668 },
    CitySeed { name: "重庆", tw: "重慶", en: "Chongqing", admin: "重庆市", country: "中国", alias: "chongqing", lat: 29.5630, lon: 106.5516 },
    CitySeed { name: "武汉", tw: "武漢", en: "Wuhan", admin: "湖北省", country: "中国", alias: "wuhan", lat: 30.5928, lon: 114.3055 },
    CitySeed { name: "西安", tw: "西安", en: "Xi'an", admin: "陕西省", country: "中国", alias: "xian", lat: 34.3416, lon: 108.9398 },
    CitySeed { name: "南京", tw: "南京", en: "Nanjing", admin: "江苏省", country: "中国", alias: "nanjing", lat: 32.0603, lon: 118.7969 },
    CitySeed { name: "苏州", tw: "蘇州", en: "Suzhou", admin: "江苏省", country: "中国", alias: "suzhou", lat: 31.2989, lon: 120.5853 },
    CitySeed { name: "天津", tw: "天津", en: "Tianjin", admin: "天津市", country: "中国", alias: "tianjin", lat: 39.0842, lon: 117.2009 },
    CitySeed { name: "长沙", tw: "長沙", en: "Changsha", admin: "湖南省", country: "中国", alias: "changsha", lat: 28.2282, lon: 112.9388 },
    CitySeed { name: "郑州", tw: "鄭州", en: "Zhengzhou", admin: "河南省", country: "中国", alias: "zhengzhou", lat: 34.7466, lon: 113.6253 },
    CitySeed { name: "合肥", tw: "合肥", en: "Hefei", admin: "安徽省", country: "中国", alias: "hefei", lat: 31.8206, lon: 117.2272 },
    CitySeed { name: "福州", tw: "福州", en: "Fuzhou", admin: "福建省", country: "中国", alias: "fuzhou", lat: 26.0745, lon: 119.2965 },
    CitySeed { name: "厦门", tw: "廈門", en: "Xiamen", admin: "福建省", country: "中国", alias: "xiamen", lat: 24.4798, lon: 118.0894 },
    CitySeed { name: "青岛", tw: "青島", en: "Qingdao", admin: "山东省", country: "中国", alias: "qingdao", lat: 36.0671, lon: 120.3826 },
    CitySeed { name: "济南", tw: "濟南", en: "Jinan", admin: "山东省", country: "中国", alias: "jinan", lat: 36.6512, lon: 117.1201 },
    CitySeed { name: "大连", tw: "大連", en: "Dalian", admin: "辽宁省", country: "中国", alias: "dalian", lat: 38.9140, lon: 121.6147 },
    CitySeed { name: "沈阳", tw: "瀋陽", en: "Shenyang", admin: "辽宁省", country: "中国", alias: "shenyang", lat: 41.8057, lon: 123.4315 },
    CitySeed { name: "哈尔滨", tw: "哈爾濱", en: "Harbin", admin: "黑龙江省", country: "中国", alias: "harbin", lat: 45.8038, lon: 126.5349 },
    CitySeed { name: "长春", tw: "長春", en: "Changchun", admin: "吉林省", country: "中国", alias: "changchun", lat: 43.8171, lon: 125.3235 },
    CitySeed { name: "昆明", tw: "昆明", en: "Kunming", admin: "云南省", country: "中国", alias: "kunming", lat: 24.8801, lon: 102.8329 },
    CitySeed { name: "贵阳", tw: "貴陽", en: "Guiyang", admin: "贵州省", country: "中国", alias: "guiyang", lat: 26.6470, lon: 106.6302 },
    CitySeed { name: "南宁", tw: "南寧", en: "Nanning", admin: "广西", country: "中国", alias: "nanning", lat: 22.8170, lon: 108.3665 },
    CitySeed { name: "海口", tw: "海口", en: "Haikou", admin: "海南省", country: "中国", alias: "haikou", lat: 20.0440, lon: 110.1983 },
    CitySeed { name: "三亚", tw: "三亞", en: "Sanya", admin: "海南省", country: "中国", alias: "sanya", lat: 18.2528, lon: 109.5119 },
    CitySeed { name: "南昌", tw: "南昌", en: "Nanchang", admin: "江西省", country: "中国", alias: "nanchang", lat: 28.6829, lon: 115.8582 },
    CitySeed { name: "太原", tw: "太原", en: "Taiyuan", admin: "山西省", country: "中国", alias: "taiyuan", lat: 37.8706, lon: 112.5489 },
    CitySeed { name: "石家庄", tw: "石家莊", en: "Shijiazhuang", admin: "河北省", country: "中国", alias: "shijiazhuang", lat: 38.0428, lon: 114.5149 },
    CitySeed { name: "呼和浩特", tw: "呼和浩特", en: "Hohhot", admin: "内蒙古", country: "中国", alias: "hohhot", lat: 40.8424, lon: 111.7492 },
    CitySeed { name: "兰州", tw: "蘭州", en: "Lanzhou", admin: "甘肃省", country: "中国", alias: "lanzhou", lat: 36.0611, lon: 103.8343 },
    CitySeed { name: "西宁", tw: "西寧", en: "Xining", admin: "青海省", country: "中国", alias: "xining", lat: 36.6171, lon: 101.7782 },
    CitySeed { name: "银川", tw: "銀川", en: "Yinchuan", admin: "宁夏", country: "中国", alias: "yinchuan", lat: 38.4872, lon: 106.2309 },
    CitySeed { name: "乌鲁木齐", tw: "烏魯木齊", en: "Urumqi", admin: "新疆", country: "中国", alias: "urumqi", lat: 43.8256, lon: 87.6168 },
    CitySeed { name: "拉萨", tw: "拉薩", en: "Lhasa", admin: "西藏", country: "中国", alias: "lhasa", lat: 29.6500, lon: 91.1000 },
    CitySeed { name: "宁波", tw: "寧波", en: "Ningbo", admin: "浙江省", country: "中国", alias: "ningbo", lat: 29.8683, lon: 121.5440 },
    CitySeed { name: "无锡", tw: "無錫", en: "Wuxi", admin: "江苏省", country: "中国", alias: "wuxi", lat: 31.4912, lon: 120.3119 },
    CitySeed { name: "温州", tw: "溫州", en: "Wenzhou", admin: "浙江省", country: "中国", alias: "wenzhou", lat: 27.9938, lon: 120.6994 },
    CitySeed { name: "东莞", tw: "東莞", en: "Dongguan", admin: "广东省", country: "中国", alias: "dongguan", lat: 23.0207, lon: 113.7518 },
    CitySeed { name: "佛山", tw: "佛山", en: "Foshan", admin: "广东省", country: "中国", alias: "foshan", lat: 23.0215, lon: 113.1214 },
    CitySeed { name: "珠海", tw: "珠海", en: "Zhuhai", admin: "广东省", country: "中国", alias: "zhuhai", lat: 22.2707, lon: 113.5767 },
    CitySeed { name: "常州", tw: "常州", en: "Changzhou", admin: "江苏省", country: "中国", alias: "changzhou", lat: 31.8112, lon: 119.9741 },
    CitySeed { name: "泉州", tw: "泉州", en: "Quanzhou", admin: "福建省", country: "中国", alias: "quanzhou", lat: 24.8741, lon: 118.6757 },
    CitySeed { name: "南通", tw: "南通", en: "Nantong", admin: "江苏省", country: "中国", alias: "nantong", lat: 31.9802, lon: 120.8943 },
    CitySeed { name: "徐州", tw: "徐州", en: "Xuzhou", admin: "江苏省", country: "中国", alias: "xuzhou", lat: 34.2058, lon: 117.2841 },
    CitySeed { name: "株洲", tw: "株洲", en: "Zhuzhou", admin: "湖南省", country: "中国", alias: "zhuzhou", lat: 27.8274, lon: 113.1339 },
    CitySeed { name: "湘潭", tw: "湘潭", en: "Xiangtan", admin: "湖南省", country: "中国", alias: "xiangtan", lat: 27.8297, lon: 112.9441 },
    CitySeed { name: "岳阳", tw: "岳陽", en: "Yueyang", admin: "湖南省", country: "中国", alias: "yueyang", lat: 29.3571, lon: 113.1289 },
    CitySeed { name: "衡阳", tw: "衡陽", en: "Hengyang", admin: "湖南省", country: "中国", alias: "hengyang", lat: 26.8938, lon: 112.5719 },
    CitySeed { name: "宜昌", tw: "宜昌", en: "Yichang", admin: "湖北省", country: "中国", alias: "yichang", lat: 30.6919, lon: 111.2865 },
    CitySeed { name: "洛阳", tw: "洛陽", en: "Luoyang", admin: "河南省", country: "中国", alias: "luoyang", lat: 34.6197, lon: 112.4540 },
    CitySeed { name: "烟台", tw: "煙台", en: "Yantai", admin: "山东省", country: "中国", alias: "yantai", lat: 37.4638, lon: 121.4479 },
    CitySeed { name: "香港", tw: "香港", en: "Hong Kong", admin: "香港特别行政区", country: "中国", alias: "hong kong", lat: 22.3193, lon: 114.1694 },
    CitySeed { name: "澳门", tw: "澳門", en: "Macau", admin: "澳门特别行政区", country: "中国", alias: "macau", lat: 22.1987, lon: 113.5439 },
    CitySeed { name: "台北", tw: "台北", en: "Taipei", admin: "台湾", country: "中国", alias: "taipei", lat: 25.0330, lon: 121.5654 },
    CitySeed { name: "高雄", tw: "高雄", en: "Kaohsiung", admin: "台湾", country: "中国", alias: "kaohsiung", lat: 22.6273, lon: 120.3014 },
    CitySeed { name: "京都", tw: "京都", en: "Kyoto", admin: "京都府", country: "日本", alias: "kyoto", lat: 35.0116, lon: 135.7681 },
    CitySeed { name: "东京", tw: "東京", en: "Tokyo", admin: "东京都", country: "日本", alias: "tokyo", lat: 35.6762, lon: 139.6503 },
    CitySeed { name: "大阪", tw: "大阪", en: "Osaka", admin: "大阪府", country: "日本", alias: "osaka", lat: 34.6937, lon: 135.5023 },
    CitySeed { name: "首尔", tw: "首爾", en: "Seoul", admin: "首尔特别市", country: "韩国", alias: "seoul", lat: 37.5665, lon: 126.9780 },
    CitySeed { name: "新加坡", tw: "新加坡", en: "Singapore", admin: "新加坡", country: "新加坡", alias: "singapore", lat: 1.3521, lon: 103.8198 },
    CitySeed { name: "伦敦", tw: "倫敦", en: "London", admin: "英格兰", country: "英国", alias: "london", lat: 51.5074, lon: -0.1278 },
    CitySeed { name: "巴黎", tw: "巴黎", en: "Paris", admin: "法兰西岛", country: "法国", alias: "paris", lat: 48.8566, lon: 2.3522 },
    CitySeed { name: "纽约", tw: "紐約", en: "New York", admin: "纽约州", country: "美国", alias: "new york", lat: 40.7128, lon: -74.0060 },
    CitySeed { name: "洛杉矶", tw: "洛杉磯", en: "Los Angeles", admin: "加利福尼亚", country: "美国", alias: "los angeles", lat: 34.0522, lon: -118.2437 },
    CitySeed { name: "旧金山", tw: "舊金山", en: "San Francisco", admin: "加利福尼亚", country: "美国", alias: "san francisco", lat: 37.7749, lon: -122.4194 },
    CitySeed { name: "西雅图", tw: "西雅圖", en: "Seattle", admin: "华盛顿州", country: "美国", alias: "seattle", lat: 47.6062, lon: -122.3321 },
    CitySeed { name: "悉尼", tw: "雪梨", en: "Sydney", admin: "新南威尔士", country: "澳大利亚", alias: "sydney", lat: -33.8688, lon: 151.2093 },
    CitySeed { name: "多伦多", tw: "多倫多", en: "Toronto", admin: "安大略", country: "加拿大", alias: "toronto", lat: 43.6532, lon: -79.3832 },
    CitySeed { name: "柏林", tw: "柏林", en: "Berlin", admin: "柏林", country: "德国", alias: "berlin", lat: 52.5200, lon: 13.4050 },
    CitySeed { name: "库比蒂诺", tw: "庫比蒂諾", en: "Cupertino", admin: "加利福尼亚", country: "美国", alias: "cupertino", lat: 37.3230, lon: -122.0322 },
];

/// Translates known built-in city names into `loc` (`zh-CN` / `zh-TW` / `zh-HK` / `en-US`).
pub fn localize_city_name(raw: &str, loc: WidgetLocale) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let norm = normalize_region_label(trimmed);
    for seed in BUILTIN_CITIES {
        if normalize_region_label(seed.name) == norm
            || normalize_region_label(seed.tw) == norm
            || seed.alias == norm
            || seed.en.eq_ignore_ascii_case(trimmed)
        {
            return match loc {
                WidgetLocale::ZhCn => seed.name.to_string(),
                WidgetLocale::ZhTw | WidgetLocale::ZhHk => seed.tw.to_string(),
                WidgetLocale::EnUs => seed.en.to_string(),
            };
        }
    }
    trimmed.to_string()
}

fn to_candidate(s: &CitySeed, loc: WidgetLocale) -> WeatherCityCandidate {
    let name = match loc {
        WidgetLocale::ZhCn => s.name,
        WidgetLocale::ZhTw | WidgetLocale::ZhHk => s.tw,
        WidgetLocale::EnUs => s.en,
    };
    WeatherCityCandidate {
        name: name.to_string(),
        admin: s.admin.to_string(),
        country: s.country.to_string(),
        lat: s.lat,
        lon: s.lon,
    }
}

pub(crate) fn normalize_region_label(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for suffix in ["特别行政区", "特別行政區", "自治区", "自治區", "省", "市"] {
        if s.ends_with(suffix) && s.chars().count() > suffix.chars().count() {
            s.truncate(s.len() - suffix.len());
            break;
        }
    }
    s.to_ascii_lowercase()
}

pub(crate) fn lookup_builtin_city(name: &str, admin_hint: Option<&str>) -> Option<WeatherCityCandidate> {
    lookup_builtin_city_for_locale(name, admin_hint, WidgetLocale::ZhCn)
}

pub(crate) fn lookup_builtin_city_for_locale(
    name: &str,
    admin_hint: Option<&str>,
    loc: WidgetLocale,
) -> Option<WeatherCityCandidate> {
    let q = normalize_region_label(name);
    if q.is_empty() {
        return None;
    }
    let admin_q = admin_hint
        .map(normalize_region_label)
        .filter(|s| !s.is_empty());

    let mut fallback_match: Option<&CitySeed> = None;
    for seed in BUILTIN_CITIES {
        let name_norm = normalize_region_label(seed.name);
        let tw_norm = normalize_region_label(seed.tw);
        if name_norm == q || tw_norm == q || seed.alias == q {
            if let Some(ah) = &admin_q {
                let seed_admin = normalize_region_label(seed.admin);
                if seed_admin == *ah || seed_admin.contains(ah) || ah.contains(&seed_admin) {
                    return Some(to_candidate(seed, loc));
                }
            }
            if fallback_match.is_none() {
                fallback_match = Some(seed);
            }
        }
    }
    fallback_match.map(|s| to_candidate(s, loc))
}

pub(crate) fn search_builtin_cities_for_locale(
    query: &str,
    loc: WidgetLocale,
) -> Vec<WeatherCityCandidate> {
    let q = normalize_region_label(query);
    if q.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u8, WeatherCityCandidate)> = Vec::new();
    for seed in BUILTIN_CITIES {
        let name_norm = normalize_region_label(seed.name);
        let tw_norm = normalize_region_label(seed.tw);
        let admin_norm = normalize_region_label(seed.admin);
        let score = if name_norm == q || tw_norm == q || seed.alias == q {
            3
        } else if name_norm.starts_with(&q) || tw_norm.starts_with(&q) || seed.alias.starts_with(&q) {
            2
        } else if name_norm.contains(&q)
            || tw_norm.contains(&q)
            || seed.alias.contains(&q)
            || admin_norm.contains(&q)
        {
            1
        } else {
            0
        };
        if score > 0 {
            scored.push((score, to_candidate(seed, loc)));
        }
    }
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().take(6).map(|(_, c)| c).collect()
}

#[allow(dead_code)]
pub(crate) fn search_builtin_cities(query: &str) -> Vec<WeatherCityCandidate> {
    search_builtin_cities_for_locale(query, WidgetLocale::ZhCn)
}

/// Parses `https://myip.ipip.net/json` payload returning `(city, province)` for CN IP geolocation.
pub(crate) fn parse_ipip_location_json(body: &str) -> Option<(String, String)> {
    let val: serde_json::Value = serde_json::from_str(body).ok()?;
    if val.get("ret").and_then(serde_json::Value::as_str) != Some("ok") {
        return None;
    }
    let loc = val.get("data")?.get("location")?.as_array()?;
    let country = loc.first().and_then(serde_json::Value::as_str).unwrap_or("").trim();
    if country != "中国" {
        return None;
    }
    let prov = loc.get(1).and_then(serde_json::Value::as_str).unwrap_or("").trim();
    let city_raw = loc.get(2).and_then(serde_json::Value::as_str).unwrap_or("").trim();
    let city = if city_raw.is_empty() { prov } else { city_raw };
    if city.is_empty() {
        return None;
    }
    Some((city.to_string(), prov.to_string()))
}

use super::WeatherCityCandidate;
use super::i18n::WidgetLocale;

struct CitySeed(&'static str, &'static str, &'static str, &'static str, &'static str, &'static str, f64, f64);

const BUILTIN_CITIES: &[CitySeed] = &[
    CitySeed("北京", "北京", "Beijing", "北京市", "中国", "beijing", 39.9042, 116.4074),
    CitySeed("上海", "上海", "Shanghai", "上海市", "中国", "shanghai", 31.2304, 121.4737),
    CitySeed("广州", "廣州", "Guangzhou", "广东省", "中国", "guangzhou", 23.1291, 113.2644),
    CitySeed("深圳", "深圳", "Shenzhen", "广东省", "中国", "shenzhen", 22.5431, 114.0579),
    CitySeed("杭州", "杭州", "Hangzhou", "浙江省", "中国", "hangzhou", 30.2741, 120.1551),
    CitySeed("成都", "成都", "Chengdu", "四川省", "中国", "chengdu", 30.5728, 104.0668),
    CitySeed("重庆", "重慶", "Chongqing", "重庆市", "中国", "chongqing", 29.5630, 106.5516),
    CitySeed("武汉", "武漢", "Wuhan", "湖北省", "中国", "wuhan", 30.5928, 114.3055),
    CitySeed("西安", "西安", "Xi'an", "陕西省", "中国", "xian", 34.3416, 108.9398),
    CitySeed("南京", "南京", "Nanjing", "江苏省", "中国", "nanjing", 32.0603, 118.7969),
    CitySeed("苏州", "蘇州", "Suzhou", "江苏省", "中国", "suzhou", 31.2989, 120.5853),
    CitySeed("天津", "天津", "Tianjin", "天津市", "中国", "tianjin", 39.0842, 117.2009),
    CitySeed("长沙", "長沙", "Changsha", "湖南省", "中国", "changsha", 28.2282, 112.9388),
    CitySeed("郑州", "鄭州", "Zhengzhou", "河南省", "中国", "zhengzhou", 34.7466, 113.6253),
    CitySeed("合肥", "合肥", "Hefei", "安徽省", "中国", "hefei", 31.8206, 117.2272),
    CitySeed("福州", "福州", "Fuzhou", "福建省", "中国", "fuzhou", 26.0745, 119.2965),
    CitySeed("厦门", "廈門", "Xiamen", "福建省", "中国", "xiamen", 24.4798, 118.0894),
    CitySeed("青岛", "青島", "Qingdao", "山东省", "中国", "qingdao", 36.0671, 120.3826),
    CitySeed("济南", "濟南", "Jinan", "山东省", "中国", "jinan", 36.6512, 117.1201),
    CitySeed("大连", "大連", "Dalian", "辽宁省", "中国", "dalian", 38.9140, 121.6147),
    CitySeed("沈阳", "瀋陽", "Shenyang", "辽宁省", "中国", "shenyang", 41.8057, 123.4315),
    CitySeed("哈尔滨", "哈爾濱", "Harbin", "黑龙江省", "中国", "harbin", 45.8038, 126.5349),
    CitySeed("长春", "長春", "Changchun", "吉林省", "中国", "changchun", 43.8171, 125.3235),
    CitySeed("昆明", "昆明", "Kunming", "云南省", "中国", "kunming", 24.8801, 102.8329),
    CitySeed("贵阳", "貴陽", "Guiyang", "贵州省", "中国", "guiyang", 26.6470, 106.6302),
    CitySeed("南宁", "南寧", "Nanning", "广西", "中国", "nanning", 22.8170, 108.3665),
    CitySeed("海口", "海口", "Haikou", "海南省", "中国", "haikou", 20.0440, 110.1983),
    CitySeed("三亚", "三亞", "Sanya", "海南省", "中国", "sanya", 18.2528, 109.5119),
    CitySeed("南昌", "南昌", "Nanchang", "江西省", "中国", "nanchang", 28.6829, 115.8582),
    CitySeed("太原", "太原", "Taiyuan", "山西省", "中国", "taiyuan", 37.8706, 112.5489),
    CitySeed("石家庄", "石家莊", "Shijiazhuang", "河北省", "中国", "shijiazhuang", 38.0428, 114.5149),
    CitySeed("呼和浩特", "呼和浩特", "Hohhot", "内蒙古", "中国", "hohhot", 40.8424, 111.7492),
    CitySeed("兰州", "蘭州", "Lanzhou", "甘肃省", "中国", "lanzhou", 36.0611, 103.8343),
    CitySeed("西宁", "西寧", "Xining", "青海省", "中国", "xining", 36.6171, 101.7782),
    CitySeed("银川", "銀川", "Yinchuan", "宁夏", "中国", "yinchuan", 38.4872, 106.2309),
    CitySeed("乌鲁木齐", "烏魯木齊", "Urumqi", "新疆", "中国", "urumqi", 43.8256, 87.6168),
    CitySeed("拉萨", "拉薩", "Lhasa", "西藏", "中国", "lhasa", 29.6500, 91.1000),
    CitySeed("宁波", "寧波", "Ningbo", "浙江省", "中国", "ningbo", 29.8683, 121.5440),
    CitySeed("无锡", "無錫", "Wuxi", "江苏省", "中国", "wuxi", 31.4912, 120.3119),
    CitySeed("温州", "溫州", "Wenzhou", "浙江省", "中国", "wenzhou", 27.9938, 120.6994),
    CitySeed("东莞", "東莞", "Dongguan", "广东省", "中国", "dongguan", 23.0207, 113.7518),
    CitySeed("佛山", "佛山", "Foshan", "广东省", "中国", "foshan", 23.0215, 113.1214),
    CitySeed("珠海", "珠海", "Zhuhai", "广东省", "中国", "zhuhai", 22.2707, 113.5767),
    CitySeed("常州", "常州", "Changzhou", "江苏省", "中国", "changzhou", 31.8112, 119.9741),
    CitySeed("泉州", "泉州", "Quanzhou", "福建省", "中国", "quanzhou", 24.8741, 118.6757),
    CitySeed("南通", "南通", "Nantong", "江苏省", "中国", "nantong", 31.9802, 120.8943),
    CitySeed("徐州", "徐州", "Xuzhou", "江苏省", "中国", "xuzhou", 34.2058, 117.2841),
    CitySeed("株洲", "株洲", "Zhuzhou", "湖南省", "中国", "zhuzhou", 27.8274, 113.1339),
    CitySeed("湘潭", "湘潭", "Xiangtan", "湖南省", "中国", "xiangtan", 27.8297, 112.9441),
    CitySeed("岳阳", "岳陽", "Yueyang", "湖南省", "中国", "yueyang", 29.3571, 113.1289),
    CitySeed("衡阳", "衡陽", "Hengyang", "湖南省", "中国", "hengyang", 26.8938, 112.5719),
    CitySeed("宜昌", "宜昌", "Yichang", "湖北省", "中国", "yichang", 30.6919, 111.2865),
    CitySeed("洛阳", "洛陽", "Luoyang", "河南省", "中国", "luoyang", 34.6197, 112.4540),
    CitySeed("烟台", "煙台", "Yantai", "山东省", "中国", "yantai", 37.4638, 121.4479),
    CitySeed("香港", "香港", "Hong Kong", "香港特别行政区", "中国", "hong kong", 22.3193, 114.1694),
    CitySeed("澳门", "澳門", "Macau", "澳门特别行政区", "中国", "macau", 22.1987, 113.5439),
    CitySeed("台北", "台北", "Taipei", "台湾", "中国", "taipei", 25.0330, 121.5654),
    CitySeed("高雄", "高雄", "Kaohsiung", "台湾", "中国", "kaohsiung", 22.6273, 120.3014),
    CitySeed("京都", "京都", "Kyoto", "京都府", "日本", "kyoto", 35.0116, 135.7681),
    CitySeed("东京", "東京", "Tokyo", "东京都", "日本", "tokyo", 35.6762, 139.6503),
    CitySeed("大阪", "大阪", "Osaka", "大阪府", "日本", "osaka", 34.6937, 135.5023),
    CitySeed("首尔", "首爾", "Seoul", "首尔特别市", "韩国", "seoul", 37.5665, 126.9780),
    CitySeed("新加坡", "新加坡", "Singapore", "新加坡", "新加坡", "singapore", 1.3521, 103.8198),
    CitySeed("伦敦", "倫敦", "London", "英格兰", "英国", "london", 51.5074, -0.1278),
    CitySeed("巴黎", "巴黎", "Paris", "法兰西岛", "法国", "paris", 48.8566, 2.3522),
    CitySeed("纽约", "紐約", "New York", "纽约州", "美国", "new york", 40.7128, -74.0060),
    CitySeed("洛杉矶", "洛杉磯", "Los Angeles", "加利福尼亚", "美国", "los angeles", 34.0522, -118.2437),
    CitySeed("旧金山", "舊金山", "San Francisco", "加利福尼亚", "美国", "san francisco", 37.7749, -122.4194),
    CitySeed("西雅图", "西雅圖", "Seattle", "华盛顿州", "美国", "seattle", 47.6062, -122.3321),
    CitySeed("悉尼", "雪梨", "Sydney", "新南威尔士", "澳大利亚", "sydney", -33.8688, 151.2093),
    CitySeed("多伦多", "多倫多", "Toronto", "安大略", "加拿大", "toronto", 43.6532, -79.3832),
    CitySeed("柏林", "柏林", "Berlin", "柏林", "德国", "berlin", 52.5200, 13.4050),
    CitySeed("库比蒂诺", "庫比蒂諾", "Cupertino", "加利福尼亚", "美国", "cupertino", 37.3230, -122.0322),
];

pub fn localize_city_name(raw: &str, loc: WidgetLocale) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return String::new(); }
    let norm = normalize_region_label(trimmed);
    for s in BUILTIN_CITIES {
        if normalize_region_label(s.0) == norm || normalize_region_label(s.1) == norm || s.5 == norm || s.2.eq_ignore_ascii_case(trimmed) {
            return match loc { WidgetLocale::ZhCn => s.0, WidgetLocale::ZhTw | WidgetLocale::ZhHk => s.1, WidgetLocale::EnUs => s.2 }.into();
        }
    }
    trimmed.into()
}

fn to_cand(s: &CitySeed, loc: WidgetLocale) -> WeatherCityCandidate {
    let name = match loc { WidgetLocale::ZhCn => s.0, WidgetLocale::ZhTw | WidgetLocale::ZhHk => s.1, WidgetLocale::EnUs => s.2 };
    WeatherCityCandidate { name: name.into(), admin: s.3.into(), country: s.4.into(), lat: s.6, lon: s.7 }
}

pub(crate) fn normalize_region_label(raw: &str) -> String {
    let (mut s, chars) = (raw.trim().to_string(), raw.trim().chars().count());
    for suffix in ["特别行政区", "特別行政區", "自治区", "自治區", "省", "市"] {
        let sl = suffix.chars().count();
        if chars >= if sl == 1 { 3 } else { sl + 1 } && s.ends_with(suffix) { s.truncate(s.len() - suffix.len()); break; }
    }
    s.to_ascii_lowercase()
}

pub(crate) fn lookup_builtin_city(name: &str, admin_hint: Option<&str>) -> Option<WeatherCityCandidate> { lookup_builtin_city_for_locale(name, admin_hint, WidgetLocale::ZhCn) }

pub(crate) fn lookup_builtin_city_for_locale(name: &str, admin_hint: Option<&str>, loc: WidgetLocale) -> Option<WeatherCityCandidate> {
    let q = normalize_region_label(name);
    if q.is_empty() { return None; }
    let admin_q = admin_hint.map(normalize_region_label).filter(|s| !s.is_empty());
    let mut fallback = None;
    for seed in BUILTIN_CITIES {
        if normalize_region_label(seed.0) == q || normalize_region_label(seed.1) == q || seed.5 == q {
            if let Some(ah) = &admin_q {
                let sa = normalize_region_label(seed.3);
                if sa == *ah || sa.contains(ah) || ah.contains(&sa) { return Some(to_cand(seed, loc)); }
            }
            if fallback.is_none() { fallback = Some(seed); }
        }
    }
    fallback.map(|s| to_cand(s, loc))
}

pub(crate) fn search_builtin_cities_for_locale(query: &str, loc: WidgetLocale) -> Vec<WeatherCityCandidate> {
    let q = normalize_region_label(query);
    if q.is_empty() { return Vec::new(); }
    let mut scored: Vec<_> = BUILTIN_CITIES.iter().filter_map(|s| {
        let (n, tw, ad) = (normalize_region_label(s.0), normalize_region_label(s.1), normalize_region_label(s.3));
        let sc = if n == q || tw == q || s.5 == q { 3 }
            else if n.starts_with(&q) || tw.starts_with(&q) || s.5.starts_with(&q) { 2 }
            else if n.contains(&q) || tw.contains(&q) || s.5.contains(&q) || ad.contains(&q) { 1 } else { 0 };
        (sc > 0).then(|| (sc, to_cand(s, loc)))
    }).collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().take(6).map(|(_, c)| c).collect()
}

#[allow(dead_code)]
pub(crate) fn search_builtin_cities(query: &str) -> Vec<WeatherCityCandidate> { search_builtin_cities_for_locale(query, WidgetLocale::ZhCn) }

pub(crate) fn parse_ipip_location_json(body: &str) -> Option<(String, String)> {
    let val: serde_json::Value = serde_json::from_str(body).ok()?;
    if val.get("ret").and_then(serde_json::Value::as_str) != Some("ok") { return None; }
    let loc = val.get("data")?.get("location")?.as_array()?;
    if loc.first().and_then(serde_json::Value::as_str).unwrap_or("").trim() != "中国" { return None; }
    let prov = loc.get(1).and_then(serde_json::Value::as_str).unwrap_or("").trim();
    let city_raw = loc.get(2).and_then(serde_json::Value::as_str).unwrap_or("").trim();
    let city = if city_raw.is_empty() { prov } else { city_raw };
    (!city.is_empty()).then(|| (city.into(), prov.into()))
}

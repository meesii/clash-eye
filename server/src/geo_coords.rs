use crate::geoip::GeoInfo;

/// 默认内网网关锚点坐标（中国东南沿海，与广东、上海、香港、台湾等周边节点均保持清晰弧线间距）。
pub const HOME_GATEWAY_LON: f64 = 118.58;
pub const HOME_GATEWAY_LAT: f64 = 25.42;

/// 根据 `GeoInfo` 解析目标落点的经纬度 `(lon, lat)`：优先匹配海外数据中心城市与中国各省会，最后回退到国家中心点。
pub fn resolve_geo_coords(geo: &GeoInfo) -> (f64, f64) {
    let code = geo.country_code.as_str();
    match code {
        "HK" => return (114.17, 22.32),
        "MO" => return (113.54, 22.19),
        "TW" => return (121.56, 25.03),
        "CN" => return resolve_china_province_coords(&geo.province, &geo.city),
        _ => {}
    }

    if let Some(city_coords) = resolve_global_city_coords(&geo.city, &geo.province) {
        return city_coords;
    }

    resolve_country_centroid(code)
}

/// 从代理节点或前置跳板名称中推断中继机房所在地区与经纬度（用于绘制两段式跨洋跳板折跃弧线）。
pub fn infer_proxy_hub_coords(node_name: &str) -> Option<(&'static str, f64, f64)> {
    let lower = node_name.to_lowercase();
    if lower.contains("香港") || lower.contains("hongkong") || lower.contains("hong kong") || has_code_token(&lower, "hk") {
        return Some(("中国香港", 114.17, 22.32));
    }
    if lower.contains("新加坡") || lower.contains("狮城") || lower.contains("singapore") || has_code_token(&lower, "sg") {
        return Some(("新加坡", 103.82, 1.35));
    }
    if lower.contains("日本") || lower.contains("东京") || lower.contains("大阪") || lower.contains("japan") || lower.contains("tokyo") || has_code_token(&lower, "jp") {
        return Some(("日本 · 东京", 139.69, 35.69));
    }
    if lower.contains("台湾") || lower.contains("台北") || lower.contains("taiwan") || lower.contains("taipei") || has_code_token(&lower, "tw") {
        return Some(("中国台湾", 121.56, 25.03));
    }
    if lower.contains("韩国") || lower.contains("首尔") || lower.contains("korea") || lower.contains("seoul") || has_code_token(&lower, "kr") {
        return Some(("韩国 · 首尔", 126.98, 37.57));
    }
    if lower.contains("美国") || lower.contains("洛杉矶") || lower.contains("圣何塞") || lower.contains("硅谷") || lower.contains("西雅图") || lower.contains("usa") || has_code_token(&lower, "us") {
        return Some(("美国西岸", -118.24, 34.05));
    }
    if lower.contains("英国") || lower.contains("伦敦") || lower.contains("london") || has_code_token(&lower, "uk") || has_code_token(&lower, "gb") {
        return Some(("英国 · 伦敦", -0.12, 51.51));
    }
    if lower.contains("德国") || lower.contains("法兰克福") || lower.contains("frankfurt") || has_code_token(&lower, "de") {
        return Some(("德国 · 法兰克福", 8.68, 50.11));
    }
    None
}

fn has_code_token(lower: &str, token: &str) -> bool {
    lower
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .any(|seg| seg == token)
}

fn resolve_china_province_coords(province: &str, city: &str) -> (f64, f64) {
    let text = if !province.is_empty() { province } else { city };
    if text.contains("广东") || city.contains("深圳") || city.contains("广州") {
        (113.26, 23.13)
    } else if text.contains("上海") {
        (121.47, 31.23)
    } else if text.contains("北京") {
        (116.40, 39.90)
    } else if text.contains("浙江") || city.contains("杭州") {
        (120.15, 30.27)
    } else if text.contains("江苏") || city.contains("南京") {
        (118.80, 32.06)
    } else if text.contains("福建") {
        // 与网关起点保持适度短弧偏移，确保同省直连弧线清晰可见
        (119.30, 26.65)
    } else if text.contains("山东") {
        (117.00, 36.65)
    } else if text.contains("四川") || city.contains("成都") {
        (104.07, 30.67)
    } else if text.contains("重庆") {
        (106.55, 29.56)
    } else if text.contains("湖北") || city.contains("武汉") {
        (114.31, 30.59)
    } else if text.contains("湖南") || city.contains("长沙") {
        (112.94, 28.23)
    } else if text.contains("河南") || city.contains("郑州") {
        (113.62, 34.75)
    } else if text.contains("河北") {
        (114.51, 38.04)
    } else if text.contains("天津") {
        (117.20, 39.08)
    } else if text.contains("陕西") || city.contains("西安") {
        (108.94, 34.34)
    } else if text.contains("安徽") {
        (117.23, 31.82)
    } else if text.contains("江西") {
        (115.86, 28.68)
    } else if text.contains("广西") {
        (108.37, 22.82)
    } else if text.contains("海南") {
        (110.33, 20.03)
    } else if text.contains("云南") {
        (102.83, 24.88)
    } else if text.contains("贵州") {
        (106.63, 26.65)
    } else if text.contains("辽宁") {
        (123.43, 41.80)
    } else if text.contains("吉林") {
        (125.32, 43.82)
    } else if text.contains("黑龙江") {
        (126.53, 45.80)
    } else if text.contains("山西") {
        (112.55, 37.87)
    } else if text.contains("内蒙古") {
        (111.75, 40.84)
    } else if text.contains("甘肃") {
        (103.83, 36.06)
    } else if text.contains("宁夏") {
        (106.23, 38.49)
    } else if text.contains("青海") {
        (101.78, 36.62)
    } else if text.contains("新疆") {
        (87.62, 43.83)
    } else if text.contains("西藏") {
        (91.14, 29.65)
    } else {
        (114.31, 30.59)
    }
}

fn resolve_global_city_coords(city: &str, province: &str) -> Option<(f64, f64)> {
    let city_lower = city.to_ascii_lowercase();
    let prov_lower = province.to_ascii_lowercase();

    if city_lower.contains("san francisco") || city_lower.contains("oakland") {
        return Some((-122.68, 38.05));
    }
    if city_lower.contains("mountain view")
        || city_lower.contains("palo alto")
        || city_lower.contains("sunnyvale")
    {
        return Some((-121.95, 37.25));
    }
    if city_lower.contains("santa clara")
        || city_lower.contains("san jose")
        || city_lower.contains("fremont")
    {
        return Some((-121.30, 36.80));
    }
    if city_lower.contains("los angeles")
        || city_lower.contains("irvine")
        || city_lower.contains("san diego")
    {
        return Some((-118.24, 34.05));
    }
    if city_lower.contains("seattle")
        || city_lower.contains("redmond")
        || prov_lower.contains("washington")
    {
        return Some((-122.33, 47.61));
    }
    if city_lower.contains("portland")
        || city_lower.contains("hillsboro")
        || city_lower.contains("the dalles")
        || prov_lower.contains("oregon")
    {
        return Some((-122.68, 45.52));
    }
    if city_lower.contains("salt lake") || prov_lower.contains("utah") {
        return Some((-111.89, 40.76));
    }
    if city_lower.contains("ashburn")
        || city_lower.contains("reston")
        || prov_lower.contains("virginia")
    {
        return Some((-77.49, 39.04));
    }
    if city_lower.contains("new york")
        || city_lower.contains("newark")
        || city_lower.contains("secaucus")
        || prov_lower.contains("new york")
    {
        return Some((-74.01, 40.71));
    }
    if city_lower.contains("boston") || prov_lower.contains("massachusetts") {
        return Some((-71.06, 42.36));
    }
    if city_lower.contains("atlanta") || prov_lower.contains("georgia") {
        return Some((-84.39, 33.75));
    }
    if city_lower.contains("dallas")
        || city_lower.contains("houston")
        || city_lower.contains("austin")
        || prov_lower.contains("texas")
    {
        return Some((-96.80, 32.78));
    }
    if city_lower.contains("chicago") || prov_lower.contains("illinois") {
        return Some((-87.63, 41.88));
    }
    if city_lower.contains("council bluffs") || prov_lower.contains("iowa") {
        return Some((-95.86, 41.26));
    }
    if city_lower.contains("columbus") || prov_lower.contains("ohio") {
        return Some((-82.99, 39.96));
    }
    if city_lower.contains("kansas city") || prov_lower.contains("missouri") {
        return Some((-94.58, 39.10));
    }
    if city_lower.contains("miami") || prov_lower.contains("florida") {
        return Some((-80.19, 25.76));
    }
    if city_lower.contains("scottsville") || prov_lower.contains("kentucky") {
        return Some((-86.20, 36.75));
    }
    if city_lower.contains("phoenix") || prov_lower.contains("arizona") {
        return Some((-112.07, 33.45));
    }
    if city_lower.contains("denver") || prov_lower.contains("colorado") {
        return Some((-104.99, 39.74));
    }
    if prov_lower.contains("california") {
        return Some((-119.85, 36.15));
    }

    if city_lower.contains("tokyo") {
        return Some((139.69, 35.69));
    }
    if city_lower.contains("osaka") {
        return Some((135.50, 34.69));
    }
    if city_lower.contains("seoul") {
        return Some((126.98, 37.57));
    }
    if city_lower.contains("singapore") {
        return Some((103.82, 1.35));
    }
    if city_lower.contains("sydney") {
        return Some((151.21, -33.87));
    }
    if city_lower.contains("brisbane") || prov_lower.contains("queensland") {
        return Some((153.03, -27.47));
    }
    if city_lower.contains("melbourne") {
        return Some((144.96, -37.81));
    }
    if city_lower.contains("toronto") {
        return Some((-79.38, 43.65));
    }
    if city_lower.contains("vancouver") {
        return Some((-123.12, 49.28));
    }
    if city_lower.contains("london") {
        return Some((-0.12, 51.51));
    }
    if city_lower.contains("frankfurt") {
        return Some((8.68, 50.11));
    }
    if city_lower.contains("amsterdam") {
        return Some((4.90, 52.37));
    }
    if city_lower.contains("paris") {
        return Some((2.35, 48.86));
    }
    if city_lower.contains("dublin") {
        return Some((-6.26, 53.35));
    }
    if city_lower.contains("zurich") {
        return Some((8.54, 47.37));
    }
    if city_lower.contains("stockholm") {
        return Some((18.07, 59.33));
    }
    if city_lower.contains("moscow") {
        return Some((37.62, 55.75));
    }
    if city_lower.contains("mumbai") {
        return Some((72.88, 19.08));
    }

    None
}

fn resolve_country_centroid(code: &str) -> (f64, f64) {
    match code {
        "US" => (-98.58, 39.83),
        "JP" => (139.69, 35.69),
        "SG" => (103.82, 1.35),
        "KR" => (126.98, 37.57),
        "GB" => (-0.12, 51.51),
        "DE" => (8.68, 50.11),
        "FR" => (2.35, 48.86),
        "NL" => (4.90, 52.37),
        "CA" => (-79.38, 43.65),
        "AU" => (151.21, -33.87),
        "RU" => (37.62, 55.75),
        "IN" => (77.21, 28.61),
        "ID" => (106.85, -6.21),
        "MY" => (101.69, 3.14),
        "TH" => (100.50, 13.76),
        "VN" => (105.83, 21.03),
        "PH" => (120.98, 14.60),
        "TR" => (28.98, 41.01),
        "BR" => (-46.63, -23.55),
        "AR" => (-58.38, -34.60),
        "CL" => (-70.67, -33.45),
        "MX" => (-99.13, 19.43),
        "IT" => (12.50, 41.90),
        "ES" => (-3.70, 40.42),
        "PT" => (-9.14, 38.72),
        "CH" => (8.54, 47.37),
        "SE" => (18.07, 59.33),
        "NO" => (10.75, 59.91),
        "FI" => (24.94, 60.17),
        "DK" => (12.57, 55.68),
        "IE" => (-6.26, 53.35),
        "AT" => (16.37, 48.21),
        "BE" => (4.35, 50.85),
        "LU" => (6.13, 49.61),
        "PL" => (21.01, 52.23),
        "CZ" => (14.44, 50.08),
        "HU" => (19.04, 47.50),
        "RO" => (26.10, 44.43),
        "UA" => (30.52, 50.45),
        "IL" => (34.78, 32.09),
        "AE" => (55.27, 25.20),
        "SA" => (46.68, 24.71),
        "ZA" => (28.05, -26.20),
        "NZ" => (174.76, -36.85),
        _ => (114.17, 22.32),
    }
}

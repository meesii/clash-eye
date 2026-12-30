use std::collections::HashMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, RwLock};

use serde::Serialize;

const EMBEDDED_XDB: &[u8] = include_bytes!("../assets/ip2region_v4.xdb");
const HEADER_INFO_LEN: usize = 256;
const VECTOR_INDEX_COLS: usize = 256;
const VECTOR_INDEX_SIZE: usize = 8;
const SEGMENT_INDEX_SIZE: usize = 14;
const MIN_XDB_LEN: usize = HEADER_INFO_LEN + VECTOR_INDEX_COLS * VECTOR_INDEX_COLS * VECTOR_INDEX_SIZE;

const SHARD_COUNT: usize = 16;
const SHARD_MASK: usize = SHARD_COUNT - 1;
const MAX_ENTRIES_PER_SHARD: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GeoInfo {
    /// 两位大写国家/地区代码（如 `CN`, `HK`, `MO`, `TW`, `US`, `JP`；内网地址为 `LAN`）。
    pub country_code: String,
    /// 中文国家或地区名称（如 `中国`, `中国香港`, `美国`, `日本`）。
    pub country: String,
    /// 省/州/直辖市名称（无则为空字符串）。
    pub province: String,
    /// 城市名称（无则为空字符串）。
    pub city: String,
    /// 运营商或云厂商（如 `电信`, `阿里`, `Google`, `Cloudflare`；无则为空字符串）。
    pub isp: String,
    /// 供表格行内紧凑展示的短标签（如 `中国 · 福建`, `日本 · Tokyo`, `内网地址`）。
    pub label: String,
    /// 供 Tooltip 悬停展示的完整描述（如 `中国 · 福建省 · 宁德市 · 电信`）。
    pub detail: String,
}

impl GeoInfo {
    /// 判断归属地任一展示字段或两位国家代码是否匹配已小写化的搜索关键字。
    pub fn matches_keyword(&self, lower_needle: &str) -> bool {
        self.country_code.to_ascii_lowercase().contains(lower_needle)
            || self.label.to_lowercase().contains(lower_needle)
            || self.detail.to_lowercase().contains(lower_needle)
    }
}

#[derive(Clone)]
enum XdbSource {
    Static(&'static [u8]),
    Owned(Arc<[u8]>),
}

impl XdbSource {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Static(slice) => slice,
            Self::Owned(arc_slice) => arc_slice,
        }
    }
}

/// 基于内存只读字节切片（零锁二分检索）与 16 分片 `u32 -> Arc<GeoInfo>` 有界热点缓存的高并发 IPv4 归属地引擎。
#[derive(Clone)]
pub struct GeoIpService {
    xdb: XdbSource,
    shards: Arc<[RwLock<HashMap<u32, Arc<GeoInfo>>>; SHARD_COUNT]>,
    lan_info: Arc<GeoInfo>,
}

impl GeoIpService {
    /// 初始化 GeoIP 服务：若数据库同级目录存在外部 `ip2region_v4.xdb` 且校验合法则优先加载，否则使用编译期内嵌库。
    pub fn init(sqlite_db_path: &Path) -> Self {
        let xdb = sqlite_db_path
            .parent()
            .map(|dir| dir.join("ip2region_v4.xdb"))
            .filter(|candidate| candidate.exists())
            .and_then(|external_path| match fs::read(&external_path) {
                Ok(bytes) if validate_xdb_bytes(&bytes) => {
                    tracing::info!(
                        path = %external_path.display(),
                        size_bytes = bytes.len(),
                        "已加载外部自定义 ip2region_v4.xdb 数据库"
                    );
                    Some(XdbSource::Owned(Arc::from(bytes)))
                }
                Ok(_) => {
                    tracing::warn!(
                        path = %external_path.display(),
                        "外部 ip2region_v4.xdb 格式校验未通过，回退至内置 IP 库"
                    );
                    None
                }
                Err(err) => {
                    tracing::warn!(
                        path = %external_path.display(),
                        error = %err,
                        "读取外部 ip2region_v4.xdb 失败，回退至内置 IP 库"
                    );
                    None
                }
            })
            .unwrap_or_else(|| XdbSource::Static(EMBEDDED_XDB));

        let shards = Arc::new(std::array::from_fn(|_| {
            RwLock::new(HashMap::with_capacity(128))
        }));

        let lan_info = Arc::new(GeoInfo {
            country_code: "LAN".to_string(),
            country: "内网".to_string(),
            province: String::new(),
            city: String::new(),
            isp: "局域网".to_string(),
            label: "内网地址".to_string(),
            detail: "内网 / 本地保留地址".to_string(),
        });

        Self {
            xdb,
            shards,
            lan_info,
        }
    }

    /// 查询单个 IP 字符串的归属地信息（自动剥离可选端口，非 IPv4 字符串返回 `None`）。
    pub fn lookup(&self, raw_ip: &str) -> Option<Arc<GeoInfo>> {
        let trimmed = raw_ip.trim();
        if trimmed.is_empty() {
            return None;
        }
        let clean_ip = if let Some((ip_part, port_part)) = trimmed.rsplit_once(':')
            && !ip_part.contains(':')
            && port_part.chars().all(|ch| ch.is_ascii_digit())
        {
            ip_part
        } else {
            trimmed
        };

        let ipv4 = Ipv4Addr::from_str(clean_ip).ok()?;
        Some(self.lookup_ipv4(ipv4))
    }

    /// 查询 `Ipv4Addr` 的归属地信息：局域网/保留段 `O(1)` 直返，公网 IP 走 16 分片 `RwLock` 读缓存 + 无锁 xdb 二分。
    pub fn lookup_ipv4(&self, addr: Ipv4Addr) -> Arc<GeoInfo> {
        if is_non_public_ipv4(addr) {
            return Arc::clone(&self.lan_info);
        }

        let ip_u32 = u32::from(addr);
        let shard_idx = ((ip_u32 as usize) ^ ((ip_u32 >> 16) as usize)) & SHARD_MASK;
        let shard = &self.shards[shard_idx];

        if let Ok(read_guard) = shard.read()
            && let Some(cached) = read_guard.get(&ip_u32)
        {
            return Arc::clone(cached);
        }

        let raw_region = search_xdb_slice(self.xdb.as_bytes(), ip_u32).unwrap_or("");
        let parsed = Arc::new(parse_xdb_region(raw_region));

        if let Ok(mut write_guard) = shard.write() {
            if write_guard.len() >= MAX_ENTRIES_PER_SHARD {
                write_guard.clear();
            }
            write_guard.insert(ip_u32, Arc::clone(&parsed));
        }

        parsed
    }
}

fn validate_xdb_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < MIN_XDB_LEN {
        return false;
    }
    let start_ptr = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let end_ptr = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    start_ptr >= MIN_XDB_LEN
        && end_ptr >= start_ptr
        && end_ptr + SEGMENT_INDEX_SIZE <= bytes.len()
}

fn is_non_public_ipv4(addr: Ipv4Addr) -> bool {
    let octets = addr.octets();
    addr.is_private()
        || addr.is_loopback()
        || addr.is_link_local()
        || addr.is_unspecified()
        || addr.is_broadcast()
        || addr.is_multicast()
        // Carrier-Grade NAT 100.64.0.0/10
        || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64)
        // Mihomo TUN Fake-IP / 基准测试保留网段 198.18.0.0/15
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
}

/// 在只读 xdb 字节切片上执行 VectorIndex `O(1)` 定位 + 14 字节定长段整数二分检索（全程零锁、零内存分配）。
fn search_xdb_slice(buf: &[u8], ip_u32: u32) -> Option<&str> {
    if buf.len() < MIN_XDB_LEN {
        return None;
    }

    let il0 = ((ip_u32 >> 24) & 0xFF) as usize;
    let il1 = ((ip_u32 >> 16) & 0xFF) as usize;
    let v_off = HEADER_INFO_LEN + il0 * VECTOR_INDEX_COLS * VECTOR_INDEX_SIZE + il1 * VECTOR_INDEX_SIZE;
    if v_off + 8 > buf.len() {
        return None;
    }

    let start_ptr = u32::from_le_bytes([buf[v_off], buf[v_off + 1], buf[v_off + 2], buf[v_off + 3]]) as usize;
    let end_ptr = u32::from_le_bytes([buf[v_off + 4], buf[v_off + 5], buf[v_off + 6], buf[v_off + 7]]) as usize;
    if start_ptr == 0 || end_ptr == 0 || end_ptr < start_ptr || end_ptr + SEGMENT_INDEX_SIZE > buf.len() {
        return None;
    }

    let seg_count = (end_ptr - start_ptr) / SEGMENT_INDEX_SIZE;
    let mut low = 0usize;
    let mut high = seg_count;

    while low <= high {
        let mid = (low + high) >> 1;
        let p = start_ptr + mid * SEGMENT_INDEX_SIZE;
        let start_ip = u32::from_le_bytes([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]]);
        if ip_u32 < start_ip {
            if mid == 0 {
                break;
            }
            high = mid - 1;
            continue;
        }
        let end_ip = u32::from_le_bytes([buf[p + 4], buf[p + 5], buf[p + 6], buf[p + 7]]);
        if ip_u32 > end_ip {
            low = mid + 1;
            continue;
        }

        let data_len = u16::from_le_bytes([buf[p + 8], buf[p + 9]]) as usize;
        let data_ptr = u32::from_le_bytes([buf[p + 10], buf[p + 11], buf[p + 12], buf[p + 13]]) as usize;
        if data_len == 0 || data_ptr + data_len > buf.len() {
            return None;
        }
        return std::str::from_utf8(&buf[data_ptr..data_ptr + data_len]).ok();
    }

    None
}

fn clean_field(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" || trimmed.eq_ignore_ascii_case("reserved") {
        ""
    } else {
        trimmed
    }
}

fn parse_xdb_region(raw_region: &str) -> GeoInfo {
    let mut parts = raw_region.split('|');
    let raw_country = clean_field(parts.next().unwrap_or(""));
    let raw_province = clean_field(parts.next().unwrap_or(""));
    let raw_city = clean_field(parts.next().unwrap_or(""));
    let raw_isp = clean_field(parts.next().unwrap_or(""));
    let raw_iso = clean_field(parts.next().unwrap_or(""));

    if raw_country.is_empty() && raw_iso.is_empty() {
        return GeoInfo {
            country_code: "UN".to_string(),
            country: "未知".to_string(),
            province: String::new(),
            city: String::new(),
            isp: String::new(),
            label: "未知地区".to_string(),
            detail: "未知归属地".to_string(),
        };
    }

    // 处理中国港澳台地区独立区旗代码与展示名称
    if raw_country == "中国" {
        if raw_province.contains("香港") || raw_city.contains("香港") {
            let detail = join_non_empty(&["中国香港", raw_isp]);
            return GeoInfo {
                country_code: "HK".to_string(),
                country: "中国香港".to_string(),
                province: "香港".to_string(),
                city: "香港".to_string(),
                isp: raw_isp.to_string(),
                label: "中国香港".to_string(),
                detail,
            };
        }
        if raw_province.contains("澳门") || raw_city.contains("澳门") {
            let detail = join_non_empty(&["中国澳门", raw_isp]);
            return GeoInfo {
                country_code: "MO".to_string(),
                country: "中国澳门".to_string(),
                province: "澳门".to_string(),
                city: "澳门".to_string(),
                isp: raw_isp.to_string(),
                label: "中国澳门".to_string(),
                detail,
            };
        }
        if raw_province.contains("台湾") {
            let short_city = shorten_cn_region(raw_city);
            let label = if !short_city.is_empty() {
                format!("中国台湾 · {short_city}")
            } else {
                "中国台湾".to_string()
            };
            let detail = join_non_empty(&["中国台湾", raw_city, raw_isp]);
            return GeoInfo {
                country_code: "TW".to_string(),
                country: "中国台湾".to_string(),
                province: "台湾".to_string(),
                city: raw_city.to_string(),
                isp: raw_isp.to_string(),
                label,
                detail,
            };
        }

        let short_prov = shorten_cn_region(raw_province);
        let label = if !short_prov.is_empty() {
            format!("中国 · {short_prov}")
        } else if !raw_city.is_empty() {
            format!("中国 · {}", shorten_cn_region(raw_city))
        } else {
            "中国".to_string()
        };
        let detail = join_dedup_parts(&["中国", raw_province, raw_city, raw_isp]);

        return GeoInfo {
            country_code: "CN".to_string(),
            country: "中国".to_string(),
            province: raw_province.to_string(),
            city: raw_city.to_string(),
            isp: raw_isp.to_string(),
            label,
            detail,
        };
    }

    let iso_upper = if raw_iso.len() == 2 {
        raw_iso.to_ascii_uppercase()
    } else {
        infer_iso_from_country(raw_country).to_string()
    };

    let cn_country = translate_country_to_zh(&iso_upper, raw_country);
    let sub_region = if !raw_city.is_empty() && !raw_city.eq_ignore_ascii_case(raw_country) {
        raw_city
    } else if !raw_province.is_empty() && !raw_province.eq_ignore_ascii_case(raw_country) {
        raw_province
    } else {
        ""
    };

    let label = if !sub_region.is_empty() {
        format!("{cn_country} · {sub_region}")
    } else {
        cn_country.to_string()
    };
    let detail = join_dedup_parts(&[cn_country, raw_province, raw_city, raw_isp]);

    GeoInfo {
        country_code: iso_upper,
        country: cn_country.to_string(),
        province: raw_province.to_string(),
        city: raw_city.to_string(),
        isp: raw_isp.to_string(),
        label,
        detail,
    }
}

fn shorten_cn_region(name: &str) -> &str {
    for suffix in [
        "维吾尔自治区",
        "壮族自治区",
        "回族自治区",
        "特别行政区",
        "自治区",
        "省",
        "市",
    ] {
        if let Some(stripped) = name.strip_suffix(suffix)
            && !stripped.is_empty()
        {
            return stripped;
        }
    }
    name
}

fn join_non_empty(items: &[&str]) -> String {
    items
        .iter()
        .copied()
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn join_dedup_parts(items: &[&str]) -> String {
    let mut out: Vec<&str> = Vec::with_capacity(items.len());
    for &item in items {
        if item.is_empty() {
            continue;
        }
        if out.iter().any(|existing| existing.eq_ignore_ascii_case(item)) {
            continue;
        }
        out.push(item);
    }
    out.join(" · ")
}

fn infer_iso_from_country(raw_country: &str) -> &'static str {
    match raw_country {
        "美国" | "United States" => "US",
        "印度" | "India" => "IN",
        "中国" => "CN",
        _ => "UN",
    }
}

fn translate_country_to_zh<'a>(iso_code: &str, fallback: &'a str) -> &'a str {
    if fallback == "美国" || fallback == "印度" || fallback == "中国" {
        return fallback;
    }
    match iso_code {
        "US" => "美国",
        "JP" => "日本",
        "SG" => "新加坡",
        "KR" => "韩国",
        "HK" => "中国香港",
        "MO" => "中国澳门",
        "TW" => "中国台湾",
        "CN" => "中国",
        "GB" => "英国",
        "DE" => "德国",
        "FR" => "法国",
        "NL" => "荷兰",
        "CA" => "加拿大",
        "AU" => "澳大利亚",
        "RU" => "俄罗斯",
        "IN" => "印度",
        "ID" => "印尼",
        "MY" => "马来西亚",
        "TH" => "泰国",
        "VN" => "越南",
        "PH" => "菲律宾",
        "TR" => "土耳其",
        "BR" => "巴西",
        "AR" => "阿根廷",
        "CL" => "智利",
        "MX" => "墨西哥",
        "IT" => "意大利",
        "ES" => "西班牙",
        "PT" => "葡萄牙",
        "CH" => "瑞士",
        "SE" => "瑞典",
        "NO" => "挪威",
        "FI" => "芬兰",
        "DK" => "丹麦",
        "IE" => "爱尔兰",
        "AT" => "奥地利",
        "BE" => "比利时",
        "LU" => "卢森堡",
        "PL" => "波兰",
        "CZ" => "捷克",
        "HU" => "匈牙利",
        "RO" => "罗马尼亚",
        "BG" => "保加利亚",
        "GR" => "希腊",
        "UA" => "乌克兰",
        "IL" => "以色列",
        "AE" => "阿联酋",
        "SA" => "沙特",
        "ZA" => "南非",
        "EG" => "埃及",
        "NZ" => "新西兰",
        "IS" => "冰岛",
        "KP" => "朝鲜",
        "MN" => "蒙古",
        "KZ" => "哈萨克斯坦",
        "PK" => "巴基斯坦",
        "BD" => "孟加拉国",
        "LK" => "斯里兰卡",
        "NP" => "尼泊尔",
        "MM" => "缅甸",
        "KH" => "柬埔寨",
        "LA" => "老挝",
        _ => fallback,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::thread;

    use super::GeoIpService;

    #[test]
    fn lookup_domestic_overseas_hk_and_lan_concurrently() {
        let svc = GeoIpService::init(Path::new("./nonexistent/clash-eye.db"));

        let cn = svc.lookup("223.5.5.5").expect("应命中阿里云公共 DNS");
        assert_eq!(cn.country_code, "CN");
        assert_eq!(cn.country, "中国");
        assert!(cn.label.starts_with("中国"));

        let jp = svc.lookup("34.104.191.2:443").expect("应支持带端口剥离并命中日本 Google");
        assert_eq!(jp.country_code, "JP");
        assert_eq!(jp.country, "日本");

        let us = svc.lookup("8.8.8.8").expect("应命中美国 IP");
        assert_eq!(us.country_code, "US");
        assert_eq!(us.country, "美国");

        let lan = svc.lookup("192.168.1.150").expect("内网地址应直返 LAN");
        assert_eq!(lan.country_code, "LAN");
        assert_eq!(lan.label, "内网地址");

        assert!(svc.lookup("daily-cloudcode-pa.googleapis.com").is_none());

        // 验证 8 线程并发热点缓存读写安全性与指针复用
        let mut handles = Vec::new();
        for _ in 0..8 {
            let cloned = svc.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..500 {
                    let first = cloned.lookup("34.104.191.2").expect("并发查询失败");
                    let second = cloned.lookup("34.104.191.2").expect("并发缓存命中失败");
                    assert_eq!(first.country_code, "JP");
                    assert!(Arc::ptr_eq(&first, &second));
                }
            }));
        }
        for handle in handles {
            handle.join().expect("并发测试线程异常");
        }
    }
}

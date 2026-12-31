use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::collector::{CollectorSnapshot, ConnKind};
use crate::error::AppError;
use crate::geoip::{GeoInfo, GeoIpService};
use crate::storage::queries::{
    ConnLogSort, ConnectionLogItem, DeviceOption, DomainProfileRow, NewDomainRuleWindow, TimeRange,
    TrafficAccum, TrendPoint, build_trend_series, compute_upload_ratio, load_device_aliases,
    load_domain_profiles, query_paginated_connections_by_col, resolve_domain_ip_and_geo,
};

#[derive(Debug, Clone)]
pub struct DomainListFilter {
    pub range: TimeRange,
    pub search: Option<String>,
    pub source_ip: Option<String>,
    pub provider: Option<String>,
    pub trust: String,
    pub only_new: bool,
    pub sort_by: String,
    pub order_desc: bool,
    pub page: usize,
    pub page_size: usize,
}

#[derive(Debug, Serialize)]
pub struct DomainListData {
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub device_options: Vec<DeviceOption>,
    pub provider_options: Vec<String>,
    pub items: Vec<DomainListItem>,
}

#[derive(Debug, Serialize)]
pub struct DomainListItem {
    pub host: String,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub upload_ratio: f64,
    pub req_count: u64,
    pub primary_source_ip: String,
    pub primary_device_alias: String,
    pub device_count: usize,
    pub primary_provider: String,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub trust_status: String,
    pub is_new: bool,
    pub active_conn_count: usize,
    pub note: String,
    pub last_dst_ip: String,
    pub geo: Option<Arc<GeoInfo>>,
}

#[derive(Debug, Serialize)]
pub struct DomainDetailData {
    pub host: String,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub first_source_ip: String,
    pub last_dst_ip: String,
    pub geo: Option<Arc<GeoInfo>>,
    pub trust_status: String,
    pub is_new: bool,
    pub note: String,
    pub active_conn_count: usize,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub upload_ratio: f64,
    pub req_count: u64,
    pub trend: Vec<TrendPoint>,
    pub devices: Vec<DomainDeviceShare>,
    pub nodes: Vec<DomainNodeShare>,
    pub connection_total: u64,
    pub connection_page_size: usize,
    pub recent_connections: Vec<ConnectionLogItem>,
}

#[derive(Debug, Serialize)]
pub struct DomainDeviceShare {
    pub source_ip: String,
    pub alias: String,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub req_count: u64,
}

#[derive(Debug, Serialize)]
pub struct DomainNodeShare {
    pub provider_name: String,
    pub node_name: String,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub req_count: u64,
}

/// 查询域名审计分页列表、筛选项及关联信任档案、目标 IP 归属地与当前活跃连接数。
pub fn query_domain_list(
    conn: &Connection,
    geoip: &GeoIpService,
    filter: &DomainListFilter,
    now_ts: i64,
    snap: &CollectorSnapshot,
) -> Result<DomainListData, AppError> {
    let rule_win = NewDomainRuleWindow::load(conn, now_ts);
    let aliases = load_device_aliases(conn)?;
    let profiles = load_domain_profiles(conn)?;

    let mut active_by_host: HashMap<&str, usize> = HashMap::new();
    let mut live_ip_by_host: HashMap<&str, &str> = HashMap::new();
    for item in &snap.active_connections {
        if item.conn_kind == ConnKind::Client {
            *active_by_host.entry(item.host.as_str()).or_insert(0) += 1;
            if !item.dst_ip.is_empty() {
                live_ip_by_host
                    .entry(item.host.as_str())
                    .or_insert(item.dst_ip.as_str());
            }
        }
    }

    #[derive(Default)]
    struct HostAgg {
        accum: TrafficAccum,
        min_hour_ts: i64,
        max_hour_ts: i64,
        by_device: HashMap<String, TrafficAccum>,
        by_provider: HashMap<String, TrafficAccum>,
    }

    let mut all_devices_set: BTreeSet<String> = BTreeSet::new();
    let mut all_providers_set: BTreeSet<String> = BTreeSet::new();
    let mut host_map: HashMap<String, HostAgg> = HashMap::new();

    let search_needle = filter
        .search
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty())
        .map(str::to_lowercase);
    let source_ip_filter = filter
        .source_ip
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty());
    let provider_filter = filter
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty());

    let start_opt = filter.range.start_hour_ts(now_ts);
    let mut stmt = conn.prepare(
        "SELECT host, source_ip, provider_name,
                SUM(upload_bytes), SUM(download_bytes), SUM(req_count),
                MIN(hour_ts), MAX(hour_ts)
         FROM hourly_stats
         WHERE conn_kind = 'client' AND (?1 IS NULL OR hour_ts >= ?1)
         GROUP BY host, source_ip, provider_name",
    )?;
    let rows = stmt.query_map(params![start_opt], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?.max(0) as u64,
            row.get::<_, i64>(4)?.max(0) as u64,
            row.get::<_, i64>(5)?.max(0) as u64,
            row.get::<_, i64>(6)?,
            row.get::<_, i64>(7)?,
        ))
    })?;

    for row_res in rows {
        let (host, src_ip, prov, up, down, reqs, min_ts, max_ts) = row_res?;
        if !src_ip.is_empty() {
            all_devices_set.insert(src_ip.clone());
        }
        if !prov.is_empty() {
            all_providers_set.insert(prov.clone());
        }

        if let Some(expected_ip) = source_ip_filter
            && src_ip != expected_ip
        {
            continue;
        }
        if let Some(expected_prov) = provider_filter
            && prov != expected_prov
        {
            continue;
        }

        let entry = host_map.entry(host).or_insert_with(|| HostAgg {
            accum: TrafficAccum::default(),
            min_hour_ts: min_ts,
            max_hour_ts: max_ts,
            by_device: HashMap::new(),
            by_provider: HashMap::new(),
        });
        entry.accum.add(up, down, reqs);
        entry.min_hour_ts = entry.min_hour_ts.min(min_ts);
        entry.max_hour_ts = entry.max_hour_ts.max(max_ts);
        if !src_ip.is_empty() {
            entry.by_device.entry(src_ip).or_default().add(up, down, reqs);
        }
        if !prov.is_empty() {
            entry.by_provider.entry(prov).or_default().add(up, down, reqs);
        }
    }

    let mut items = Vec::with_capacity(host_map.len());
    for (host, agg) in host_map {
        let profile = profiles.get(&host);
        let first_seen_at = profile
            .map(|prof| prof.first_seen_at)
            .unwrap_or(agg.min_hour_ts);
        let last_seen_at = profile
            .map(|prof| prof.last_seen_at.max(agg.max_hour_ts))
            .unwrap_or(agg.max_hour_ts);
        let trust_status = profile
            .map(|prof| prof.trust_status.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let note = profile.map(|prof| prof.note.clone()).unwrap_or_default();
        let is_new = rule_win.is_new_domain(first_seen_at);

        if filter.trust != "all" && trust_status != filter.trust {
            continue;
        }
        if filter.only_new && !is_new {
            continue;
        }

        let stored_ip = profile.map(|prof| prof.last_dst_ip.as_str());
        let live_ip = live_ip_by_host.get(host.as_str()).copied();
        let (last_dst_ip, geo) = resolve_domain_ip_and_geo(geoip, &host, stored_ip, live_ip);

        if let Some(ref needle) = search_needle {
            let matched = host.to_ascii_lowercase().contains(needle.as_str())
                || (!last_dst_ip.is_empty()
                    && last_dst_ip.to_ascii_lowercase().contains(needle.as_str()))
                || (!note.is_empty() && note.to_lowercase().contains(needle.as_str()))
                || geo
                    .as_ref()
                    .is_some_and(|info| info.matches_keyword(needle.as_str()));
            if !matched {
                continue;
            }
        }

        let device_count = agg.by_device.len();
        let primary_source_ip = pick_top_key(&agg.by_device);
        let primary_device_alias = aliases
            .get(&primary_source_ip)
            .map(|row| row.alias.clone())
            .unwrap_or_default();
        let primary_provider = pick_top_key(&agg.by_provider);
        let active_conn_count = active_by_host.get(host.as_str()).copied().unwrap_or(0);

        items.push(DomainListItem {
            host,
            upload_bytes: agg.accum.upload_bytes,
            download_bytes: agg.accum.download_bytes,
            upload_ratio: compute_upload_ratio(agg.accum.upload_bytes, agg.accum.download_bytes),
            req_count: agg.accum.req_count,
            primary_source_ip,
            primary_device_alias,
            device_count,
            primary_provider,
            first_seen_at,
            last_seen_at,
            trust_status,
            is_new,
            active_conn_count,
            note,
            last_dst_ip,
            geo,
        });
    }

    items.sort_by(|left, right| {
        let primary_cmp = match filter.sort_by.as_str() {
            "download" => left.download_bytes.cmp(&right.download_bytes),
            "req_count" => left.req_count.cmp(&right.req_count),
            "upload_ratio" => left
                .upload_ratio
                .partial_cmp(&right.upload_ratio)
                .unwrap_or(Ordering::Equal),
            "first_seen" => left.first_seen_at.cmp(&right.first_seen_at),
            _ => left.upload_bytes.cmp(&right.upload_bytes),
        };
        let ordered = if filter.order_desc {
            primary_cmp.reverse()
        } else {
            primary_cmp
        };
        ordered.then_with(|| left.host.cmp(&right.host))
    });

    let total = items.len();
    let offset = (filter.page.saturating_sub(1)).saturating_mul(filter.page_size);
    let paged_items = if offset >= total {
        Vec::new()
    } else {
        items
            .into_iter()
            .skip(offset)
            .take(filter.page_size)
            .collect()
    };

    let device_options = all_devices_set
        .into_iter()
        .map(|ip| {
            let alias = aliases
                .get(&ip)
                .map(|row| row.alias.clone())
                .unwrap_or_default();
            DeviceOption {
                source_ip: ip,
                alias,
            }
        })
        .collect();
    let provider_options = all_providers_set.into_iter().collect();

    Ok(DomainListData {
        total,
        page: filter.page,
        page_size: filter.page_size,
        device_options,
        provider_options,
        items: paged_items,
    })
}

/// 查询单个域名的右侧抽屉详情：档案、目标 IP 归属地、趋势、设备分布、节点分布及首页连接明细。
pub fn query_domain_detail(
    conn: &Connection,
    geoip: &GeoIpService,
    host: &str,
    range: TimeRange,
    now_ts: i64,
    snap: &CollectorSnapshot,
) -> Result<DomainDetailData, AppError> {
    let rule_win = NewDomainRuleWindow::load(conn, now_ts);
    let aliases = load_device_aliases(conn)?;
    let start_opt = range.start_hour_ts(now_ts);

    let profile: Option<DomainProfileRow> = conn
        .query_row(
            "SELECT first_seen_at, last_seen_at, first_source_ip, last_dst_ip, trust_status, note
             FROM domain_profiles
             WHERE host = ?1",
            params![host],
            |row| {
                Ok(DomainProfileRow {
                    first_seen_at: row.get(0)?,
                    last_seen_at: row.get(1)?,
                    first_source_ip: row.get(2)?,
                    last_dst_ip: row.get(3)?,
                    trust_status: row.get(4)?,
                    note: row.get(5)?,
                })
            },
        )
        .optional()?;

    let mut total = TrafficAccum::default();
    let mut hourly_buckets: HashMap<i64, TrafficAccum> = HashMap::new();
    let mut by_device: HashMap<String, TrafficAccum> = HashMap::new();
    let mut by_node: HashMap<(String, String), TrafficAccum> = HashMap::new();
    let mut min_hour_ts: Option<i64> = None;
    let mut max_hour_ts: Option<i64> = None;

    {
        let mut stmt = conn.prepare(
            "SELECT hour_ts, source_ip, provider_name, node_name, upload_bytes, download_bytes, req_count
             FROM hourly_stats
             WHERE conn_kind = 'client' AND host = ?1 AND (?2 IS NULL OR hour_ts >= ?2)",
        )?;
        let rows = stmt.query_map(params![host, start_opt], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?.max(0) as u64,
                row.get::<_, i64>(5)?.max(0) as u64,
                row.get::<_, i64>(6)?.max(0) as u64,
            ))
        })?;
        for row_res in rows {
            let (hour_ts, src_ip, prov, node, up, down, reqs) = row_res?;
            total.add(up, down, reqs);
            hourly_buckets.entry(hour_ts).or_default().add(up, down, reqs);
            if !src_ip.is_empty() {
                by_device.entry(src_ip).or_default().add(up, down, reqs);
            }
            by_node.entry((prov, node)).or_default().add(up, down, reqs);
            min_hour_ts = Some(min_hour_ts.map_or(hour_ts, |prev| prev.min(hour_ts)));
            max_hour_ts = Some(max_hour_ts.map_or(hour_ts, |prev| prev.max(hour_ts)));
        }
    }

    let mut active_conn_count = 0usize;
    let mut live_dst_ip: Option<&str> = None;
    for item in &snap.active_connections {
        if item.conn_kind == ConnKind::Client && item.host == host {
            active_conn_count += 1;
            if live_dst_ip.is_none() && !item.dst_ip.is_empty() {
                live_dst_ip = Some(item.dst_ip.as_str());
            }
        }
    }

    let first_seen_at = profile
        .as_ref()
        .map(|prof| prof.first_seen_at)
        .or(min_hour_ts)
        .unwrap_or(0);
    let last_seen_at = profile
        .as_ref()
        .map(|prof| prof.last_seen_at.max(max_hour_ts.unwrap_or(0)))
        .or(max_hour_ts)
        .unwrap_or(0);
    let first_source_ip = profile
        .as_ref()
        .map(|prof| prof.first_source_ip.clone())
        .unwrap_or_default();
    let trust_status = profile
        .as_ref()
        .map(|prof| prof.trust_status.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let note = profile
        .as_ref()
        .map(|prof| prof.note.clone())
        .unwrap_or_default();
    let is_new = first_seen_at > 0 && rule_win.is_new_domain(first_seen_at);

    let mut devices: Vec<DomainDeviceShare> = by_device
        .into_iter()
        .map(|(ip, acc)| {
            let alias = aliases
                .get(&ip)
                .map(|row| row.alias.clone())
                .unwrap_or_default();
            DomainDeviceShare {
                source_ip: ip,
                alias,
                upload_bytes: acc.upload_bytes,
                download_bytes: acc.download_bytes,
                req_count: acc.req_count,
            }
        })
        .collect();
    devices.sort_by(|left, right| {
        right
            .upload_bytes
            .cmp(&left.upload_bytes)
            .then_with(|| right.download_bytes.cmp(&left.download_bytes))
            .then_with(|| left.source_ip.cmp(&right.source_ip))
    });

    let mut nodes: Vec<DomainNodeShare> = by_node
        .into_iter()
        .map(|((provider_name, node_name), acc)| DomainNodeShare {
            provider_name,
            node_name,
            upload_bytes: acc.upload_bytes,
            download_bytes: acc.download_bytes,
            req_count: acc.req_count,
        })
        .collect();
    nodes.sort_by(|left, right| {
        right
            .upload_bytes
            .cmp(&left.upload_bytes)
            .then_with(|| right.download_bytes.cmp(&left.download_bytes))
            .then_with(|| left.node_name.cmp(&right.node_name))
    });

    let trend = build_trend_series(range, now_ts, &hourly_buckets);
    let first_page = query_paginated_connections_by_col(
        conn,
        geoip,
        snap,
        "host",
        host,
        ConnLogSort::TimeDesc,
        1,
        30,
    )?;

    let stored_or_log_ip = profile
        .as_ref()
        .map(|prof| prof.last_dst_ip.as_str())
        .filter(|ip| !ip.is_empty())
        .or_else(|| {
            first_page
                .items
                .iter()
                .map(|item| item.dst_ip.as_str())
                .find(|ip| !ip.is_empty())
        });
    let (last_dst_ip, geo) =
        resolve_domain_ip_and_geo(geoip, host, stored_or_log_ip, live_dst_ip);

    Ok(DomainDetailData {
        host: host.to_string(),
        first_seen_at,
        last_seen_at,
        first_source_ip,
        last_dst_ip,
        geo,
        trust_status,
        is_new,
        note,
        active_conn_count,
        upload_bytes: total.upload_bytes,
        download_bytes: total.download_bytes,
        upload_ratio: compute_upload_ratio(total.upload_bytes, total.download_bytes),
        req_count: total.req_count,
        trend,
        devices,
        nodes,
        connection_total: first_page.total,
        connection_page_size: first_page.page_size,
        recent_connections: first_page.items,
    })
}

fn pick_top_key(map: &HashMap<String, TrafficAccum>) -> String {
    map.iter()
        .max_by(|(left_key, left_acc), (right_key, right_acc)| {
            left_acc
                .total_bytes()
                .cmp(&right_acc.total_bytes())
                .then_with(|| left_acc.upload_bytes.cmp(&right_acc.upload_bytes))
                .then_with(|| right_key.cmp(left_key))
        })
        .map(|(key, _)| key.clone())
        .unwrap_or_default()
}
